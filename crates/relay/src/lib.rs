mod admission;
mod checkpoint;
mod delivery;
mod direct;
mod frames;
use direct::Generation;
#[cfg(feature = "lab")]
pub use direct::serve_direct_local;
pub use direct::{serve_direct, serve_direct_until};
#[cfg(target_os = "linux")]
pub mod installation;
mod log;
use admission::Peer;
mod presence;
mod register;
#[cfg(target_os = "linux")]
pub use log::DailyBackup;
pub use log::{Admission, Commit, Log, Snapshot, credential_digest};
#[cfg(feature = "restore")]
pub use log::{Archive, Rebuild};
pub use presence::Presence;

use anyhow::{Result, anyhow, bail};
use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::Response,
    routing::get,
};
use futures_util::StreamExt;
use mellow_wire::{Entry, Envelope, Id, MAX_FRAME, Reply, Request, Seq, Stop, Stream, VERSION};
use std::sync::{Arc, Mutex};
use tokio::{
    sync::broadcast,
    time::{Duration, interval, timeout},
};

#[derive(Clone)]
struct Relay {
    generation: Generation,
    transport: Option<mellow_wire::link::Transport>,
    db: Arc<Mutex<Log>>,
    transfers: Arc<tokio::sync::Semaphore>,
    events: broadcast::Sender<Arc<Entry>>,
    frames: broadcast::Sender<frames::Report>,
    changes: tokio::sync::watch::Sender<mellow_wire::devices::Revision>,
    trace: Option<tokio::sync::mpsc::Sender<CommitTrace>>,
}

pub struct CommitTrace {
    pub op: Id,
    pub at: std::time::Instant,
    pub sealed_bytes: usize,
}

pub fn router(db: Log) -> Router {
    traced_router(db, None)
}

/// The optional observer is for the in-process lab. Never let it delay a real write.
pub fn traced_router(db: Log, trace: Option<tokio::sync::mpsc::Sender<CommitTrace>>) -> Router {
    bound_router(db, trace, Generation::default())
}

fn bound_router(
    db: Log,
    trace: Option<tokio::sync::mpsc::Sender<CommitTrace>>,
    generation: Generation,
) -> Router {
    let (events, _) = broadcast::channel(128);
    let mut routes = Router::new().route("/v1/live", get(upgrade));
    if db.is_personal() {
        routes = routes
            .route(mellow_wire::checkpoint::PATH, get(checkpoint::upgrade))
            .route("/v1/link", get(register::upgrade))
            .route("/v1/devices", get(register::upgrade))
            .route("/v1/recovery", get(register::upgrade));
    }
    routes.with_state(Relay {
        generation,
        transport: db.transport().ok(),
        db: Arc::new(Mutex::new(db)),
        transfers: Arc::new(tokio::sync::Semaphore::new(4)),
        events,
        frames: broadcast::channel(64).0,
        changes: tokio::sync::watch::channel(Default::default()).0,
        trace,
    })
}

impl Relay {
    async fn with_log<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Log) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.db.clone();
        let generation = self.generation.clone();
        tokio::task::spawn_blocking(move || {
            // Cancelling a socket does not cancel work already queued on
            // the blocking pool. Finish it before the database key changes.
            let _generation = generation;
            let mut guard = db.lock().map_err(|_| anyhow!("Relay storage stopped."))?;
            work(&mut guard)
        })
        .await?
    }
}

// Publish inside the same single-writer section as the durable append.
// Writer tasks can otherwise resume on different executors in reverse order.
async fn append(
    relay: &Relay,
    device: Id,
    stream: Stream,
    envelopes: Vec<Envelope>,
) -> Result<Result<Vec<Reply>, Stop>> {
    let notify = relay.events.clone();
    let trace = relay.trace.clone();
    relay
        .with_log(move |db| {
            let ops: Vec<_> = envelopes.iter().map(|e| e.header.op).collect();
            let result = db.append_batch(device, stream, envelopes)?;
            Ok(result.map(|committed| {
                let at = std::time::Instant::now();
                let mut receipts = Vec::with_capacity(ops.len());
                for (op, commit) in ops.into_iter().zip(committed) {
                    let seq = match commit {
                        Commit::Fresh(entry) => {
                            mellow_wire::stages::relayed(op);
                            let seq = entry.seq;
                            if let Some(trace) = &trace {
                                let _ = trace.try_send(CommitTrace {
                                    op,
                                    at,
                                    sealed_bytes: entry.envelope.sealed.len(),
                                });
                            }
                            let _ = notify.send(Arc::new(entry));
                            seq
                        }
                        Commit::Duplicate(seq) => seq,
                    };
                    receipts.push(Reply::Receipt { op, seq });
                }
                receipts
            }))
        })
        .await
}

async fn upgrade(
    State(relay): State<Relay>,
    Peer { digest, lease }: Peer,
    observer: Option<axum::Extension<Presence>>,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    let device = relay
        .with_log(move |db| db.authenticate(&digest))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(ws
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .write_buffer_size(delivery::BUFFER)
        .on_upgrade(move |mut ws| {
            relay.generation.clone().during(async move {
                let _lease = lease;
                let _ = session(&relay, device, &mut ws, observer.map(|e| e.0)).await;
            })
        }))
}

const IO: Duration = Duration::from_secs(8);
async fn send(ws: &mut WebSocket, reply: &Reply) -> Result<()> {
    timeout(
        IO,
        ws.send(Message::Text(serde_json::to_string(reply)?.into())),
    )
    .await??;
    Ok(())
}

async fn checked<T>(ws: &mut WebSocket, result: Result<T, Stop>) -> Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(reason) => {
            send(ws, &Reply::Stop(reason)).await?;
            bail!("Stream stopped.")
        }
    }
}

#[derive(Clone, Copy)]
struct Feed {
    device: Id,
    stream: Stream,
    compact: bool,
}

async fn catch_up(
    relay: &Relay,
    ws: &mut WebSocket,
    feed: Feed,
    cursor: &mut Seq,
    checkpoint: Option<Seq>,
    offer_frames: bool,
) -> Result<()> {
    let Feed {
        device,
        stream,
        compact,
    } = feed;
    let since = *cursor;
    let head = checked(
        ws,
        relay
            .with_log(move |log| log.follow(device, stream, since))
            .await?,
    )
    .await?;
    while *cursor < head {
        let after = *cursor;
        let entries = checked(
            ws,
            relay
                .with_log(move |log| log.read(device, stream, after, head))
                .await?,
        )
        .await?;
        let through = entries
            .last()
            .ok_or_else(|| anyhow!("Missing replay entries."))?
            .seq;
        delivery::send_ready(ws, compact, entries.into_iter().map(Reply::Entry)).await?;
        *cursor = through;
    }
    send(
        ws,
        &Reply::Watermark {
            stream,
            head,
            checkpoint,
            frames: offer_frames.then_some(mellow_wire::frames::VERSION),
            compact: compact.then_some(mellow_wire::compact::VERSION),
        },
    )
    .await
}

fn record_frame_receipts(frames: &mut Option<frames::Check>, receipts: &[Reply]) {
    if let Some(check) = frames {
        for receipt in receipts {
            if let Reply::Receipt { seq, .. } = receipt {
                check.committed(*seq);
            }
        }
    }
}

async fn session(
    relay: &Relay,
    device: Id,
    ws: &mut WebSocket,
    observer: Option<Presence>,
) -> Result<()> {
    let Some(Ok(Message::Text(first))) = timeout(IO, ws.recv()).await? else {
        return Ok(());
    };
    let (version, stream, mut cursor, child, linked, positions, offered) =
        match serde_json::from_str(&first)? {
            Request::Follow {
                version,
                stream,
                cursor,
                positions,
                compact,
            } => (version, stream, cursor, None, None, positions, compact),
            Request::FollowSpace {
                version,
                parent,
                stream,
                cursor,
                create,
                positions,
                compact,
            } => (
                version,
                stream,
                cursor,
                Some((parent, create)),
                None,
                positions,
                compact,
            ),
            Request::FollowLinked {
                version,
                parent,
                stream,
                cursor,
                create,
                card,
                revision,
                checkpoint,
                positions,
                compact,
            } if parent.is_some() || !create => (
                version,
                stream,
                cursor,
                parent.map(|id| (id, create)),
                Some((revision, card, checkpoint)),
                positions,
                compact,
            ),
            _ => return Ok(()),
        };
    let feed = Feed {
        device,
        stream,
        compact: offered == Some(mellow_wire::compact::VERSION),
    };
    if version != VERSION {
        return send(ws, &Reply::Stop(Stop::Unsupported)).await;
    }
    if !positions.is_empty() {
        let account = child.map(|(parent, _)| parent).unwrap_or(stream);
        let continuity = relay
            .with_log(move |log| log.check_positions(device, account, stream.scope, &positions))
            .await?;
        checked(ws, continuity).await?;
    }
    // Subscribe before registration so a change cannot fall between
    // accepting the client's revision and waiting for the next update.
    let mut changes = relay.changes.subscribe();
    let linked_client = linked.is_some();
    let known = linked.as_ref().map(|(r, _, _)| *r).unwrap_or_default();
    let checkpoint = linked.as_ref().and_then(|(_, _, v)| *v);
    if let Some((revision, card, _)) = linked {
        let account = child.map(|(parent, _)| parent).unwrap_or(stream);
        let registration = relay
            .with_log(move |log| log.register_card(device, account, revision, &card))
            .await?;
        checked(ws, registration).await?;
    } else if relay
        .with_log(|db| {
            if db.is_personal() {
                Ok(db.delivery_revision()?.number > 0)
            } else {
                Ok(false)
            }
        })
        .await?
    {
        return send(ws, &Reply::Stop(Stop::Rekey)).await;
    }
    if let Some((parent, create)) = child {
        let registration = relay
            .with_log(move |log| log.follow_space(device, parent, stream, cursor, create))
            .await?;
        checked(ws, registration).await?;
    }
    let cached = if linked_client {
        relay
            .with_log(move |db| db.cached_position(stream))
            .await
            .ok()
    } else {
        None
    };
    // A returning client requests one entry of overlap. Older clients
    // receive only normal replay unless they explicitly opt in at zero.
    let offer = match checkpoint {
        Some(mellow_wire::checkpoint::VERSION) if cursor == 0 => {
            Some((0, mellow_wire::checkpoint::VERSION))
        }
        Some(mellow_wire::checkpoint::RESUME) => {
            Some((cursor.saturating_add(1), mellow_wire::checkpoint::RESUME))
        }
        _ => None,
    };
    if let Some((after, version)) = offer
        && cached.is_some_and(|seq| seq >= after.saturating_add(mellow_wire::checkpoint::INTERVAL))
        && relay
            .with_log(move |db| db.has_checkpoint(device, stream, known, after))
            .await
            .unwrap_or(false)
    {
        send(ws, &Reply::Checkpoint { stream, version }).await?;
        let Some(Ok(Message::Text(resume))) = timeout(Duration::from_secs(40), ws.recv()).await?
        else {
            return Ok(());
        };
        let Request::Resume { cursor: from } = serde_json::from_slice(resume.as_bytes())? else {
            return send(ws, &Reply::Stop(Stop::Invalid)).await;
        };
        cursor = from;
        if relay.with_log(|db| db.delivery_revision()).await? != known {
            return send(ws, &Reply::Stop(Stop::Rekey)).await;
        }
    }
    // Subscribe before reading the durable head. Duplicates during replay are harmless.
    let mut live = relay.events.subscribe();
    let mut heartbeat = interval(Duration::from_secs(3));
    heartbeat.tick().await;
    let mut frames = None;
    catch_up(relay, ws, feed, &mut cursor, cached, child.is_none()).await?;
    let _connected = observer
        .as_ref()
        .filter(|_| child.is_none())
        .map(|presence| presence.enter(device));
    // Limit each transaction even when the sender has a larger upload
    // window. No timer holds a single edit while waiting for more requests.
    let mut socket = ws.ready_chunks(32);
    loop {
        tokio::select! {
            _ = changes.changed() => {
                let fresh = *changes.borrow_and_update();
                if fresh.number > known.number {
                    return send(socket.get_mut(),&Reply::Stop(Stop::Rekey)).await;
                }
            }
            messages = socket.next() => {
                let Some(messages) = messages else { return Ok(()) };
                let ws = socket.get_mut();
                let mut incoming = Vec::new();
                let mut ping = false;
                for message in messages {
                    let request = match message {
                        Ok(Message::Text(body)) => serde_json::from_str(&body).map_err(|_| Stop::Invalid),
                        Ok(Message::Binary(data)) if feed.compact => mellow_wire::compact::request(&data),
                        Ok(Message::Binary(_)) => Err(Stop::Unsupported),
                        Ok(Message::Ping(_) | Message::Pong(_)) => continue,
                        _ => return Ok(()),
                    };
                    match request {
                        Err(reason) => return send(ws, &Reply::Stop(reason)).await,
                        Ok(Request::Push(envelope)) => incoming.push(envelope),
                        Ok(Request::Ping) => ping = true,
                        Ok(Request::Frames(request)) => {
                            if child.is_none()
                                && let Some(reply) = frames::receive(&mut frames, &relay.frames, request, stream, device, cursor)
                            {
                                send(ws, &Reply::Frames(reply)).await?;
                            }
                        }
                        _ => return send(ws, &Reply::Stop(Stop::Invalid)).await,
                    }
                }
                if !incoming.is_empty() {
                    let result = append(relay, device, stream, incoming).await?;
                    let receipts = checked(ws, result).await?;
                    record_frame_receipts(&mut frames, &receipts);
                    delivery::send_ready(ws, feed.compact, receipts).await?;
                }
                if ping { catch_up(relay, ws, feed, &mut cursor,None,false).await?; }
            }
            event = live.recv() => {
                let ws = socket.get_mut();
                let group = match event {
                    Ok(first) => delivery::consecutive(first, &mut live, stream, cursor),
                    Err(broadcast::error::RecvError::Lagged(_)) => None,
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                };
                if let Some(entries) = group {
                    let Some(seq) = entries.last().map(|e| e.seq) else { continue };
                    let permission = relay.with_log(move |log| log.follow(device, stream, seq)).await?;
                    checked(ws, permission).await?;
                    delivery::send_ready(ws, feed.compact, entries.into_iter().map(|e| Reply::Entry((*e).clone()))).await?;
                    cursor = seq;
                } else {
                    catch_up(relay, ws, feed, &mut cursor,None,false).await?;
                }
            },
            frame = frames::Check::next(&mut frames) => {
                if let Some(reply) = frame {
                    send(socket.get_mut(), &Reply::Frames(reply)).await?;
                }
            },
            _ = heartbeat.tick() => {
                frames::Check::expire(&mut frames, std::time::Instant::now());
                catch_up(relay, socket.get_mut(), feed, &mut cursor,None,false).await?;
            },
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::Header;

    #[tokio::test]
    async fn a_bad_tail_rolls_back_the_group_without_receipts_or_publication() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("log.sqlite");
        let mut db = Log::create(&db_path).unwrap();
        let stream = db.add_stream().unwrap();
        let (device, _) = db.enroll(stream).unwrap();
        let (events, mut live) = broadcast::channel(16);
        let relay = Relay {
            generation: Generation::default(),
            transport: db.transport().ok(),
            db: Arc::new(Mutex::new(db)),
            transfers: Arc::new(tokio::sync::Semaphore::new(4)),
            events,
            frames: broadcast::channel(64).0,
            changes: tokio::sync::watch::channel(Default::default()).0,
            trace: None,
        };
        let edit = |counter| Envelope {
            header: Header {
                version: VERSION,
                stream,
                author: device,
                counter,
                op: Id::new_v4(),
            },
            sealed: "x".repeat(60),
        };
        let first = edit(1);
        let bad = vec![first.clone(), edit(3)];
        assert!(matches!(
            append(&relay, device, stream, bad).await.unwrap(),
            Err(Stop::Invalid)
        ));
        assert!(live.is_empty());
        assert_eq!(
            Log::open(&db_path)
                .unwrap()
                .follow(device, stream, 0)
                .unwrap(),
            Ok(0)
        );
        let next = edit(2);
        let batch = vec![first.clone(), first.clone(), next.clone()];
        let receipts = append(&relay, device, stream, batch)
            .await
            .unwrap()
            .unwrap();
        for (reply, (id, at)) in receipts.iter().zip([
            (first.header.op, 1),
            (first.header.op, 1),
            (next.header.op, 2),
        ]) {
            assert!(matches!(reply,Reply::Receipt{op,seq} if *op==id && *seq==at));
        }
        assert_eq!(receipts.len(), 3);
        assert_eq!(live.try_recv().unwrap().envelope, first);
        assert_eq!(live.try_recv().unwrap().envelope, next);
        assert!(live.is_empty());
        assert_eq!(
            Log::open(&db_path)
                .unwrap()
                .follow(device, stream, 0)
                .unwrap(),
            Ok(2)
        );
    }

    #[tokio::test]
    async fn frames_batch_receipts_admit_every_author_edit_without_clearing_dedup() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("log.sqlite");
        let mut db = Log::create(&db_path).unwrap();
        let stream = db.add_stream().unwrap();
        let (author, _) = db.enroll(stream).unwrap();
        let (viewer_a, _) = db.enroll(stream).unwrap();
        let (viewer_b, _) = db.enroll(stream).unwrap();
        let (viewer_c, _) = db.enroll(stream).unwrap();
        let (viewer_d, _) = db.enroll(stream).unwrap();
        let (events, _) = broadcast::channel(16);
        let relay = Relay {
            generation: Generation::default(),
            transport: db.transport().ok(),
            db: Arc::new(Mutex::new(db)),
            transfers: Arc::new(tokio::sync::Semaphore::new(4)),
            events,
            frames: broadcast::channel(64).0,
            changes: tokio::sync::watch::channel(Default::default()).0,
            trace: None,
        };
        let edit = |who, counter| Envelope {
            header: Header {
                version: VERSION,
                stream,
                author: who,
                counter,
                op: Id::new_v4(),
            },
            sealed: "x".repeat(60),
        };
        let author_run = Id::new_v4();
        let mut author_check = None;
        assert_eq!(
            frames::receive(
                &mut author_check,
                &relay.frames,
                mellow_wire::frames::Request::Start(author_run),
                stream,
                author,
                0,
            ),
            Some(mellow_wire::frames::Reply::Started(author_run))
        );
        let report_from = |viewer, seq, cursor| {
            let run = Id::new_v4();
            let mut check = None;
            frames::receive(
                &mut check,
                &relay.frames,
                mellow_wire::frames::Request::Start(run),
                stream,
                viewer,
                0,
            );
            frames::receive(
                &mut check,
                &relay.frames,
                mellow_wire::frames::Request::Frame { run, seq },
                stream,
                viewer,
                cursor,
            );
        };
        let first = edit(author, 1);
        let second = edit(author, 2);
        let receipts = append(
            &relay,
            author,
            stream,
            vec![first.clone(), first.clone(), second.clone()],
        )
        .await
        .unwrap()
        .unwrap();
        record_frame_receipts(&mut author_check, &receipts);
        // Another device commits revision 3 in between.
        let other = edit(viewer_b, 1);
        append(&relay, viewer_b, stream, vec![other])
            .await
            .unwrap()
            .unwrap();
        let third = edit(author, 3);
        let receipts = append(&relay, author, stream, vec![third])
            .await
            .unwrap()
            .unwrap();
        record_frame_receipts(&mut author_check, &receipts);

        // First edit of the earlier batch still receives its late exact-revision reply.
        report_from(viewer_a, 1, 4);
        assert_eq!(
            frames::Check::next(&mut author_check).await,
            Some(mellow_wire::frames::Reply::Frame {
                run: author_run,
                seq: 1,
                viewer: viewer_a,
            })
        );
        // Non-author revision 3 is rejected.
        report_from(viewer_b, 3, 4);
        assert_eq!(frames::Check::next(&mut author_check).await, None);
        // Second edit of the earlier batch also receives its reply.
        report_from(viewer_c, 2, 4);
        assert_eq!(
            frames::Check::next(&mut author_check).await,
            Some(mellow_wire::frames::Reply::Frame {
                run: author_run,
                seq: 2,
                viewer: viewer_c,
            })
        );
        // Re-sending an already committed edit in a new batch keeps dedup state for seq 1.
        let fourth = edit(author, 4);
        let receipts = append(&relay, author, stream, vec![first, fourth])
            .await
            .unwrap()
            .unwrap();
        record_frame_receipts(&mut author_check, &receipts);
        report_from(viewer_a, 1, 5);
        assert_eq!(frames::Check::next(&mut author_check).await, None);
        report_from(viewer_d, 1, 5);
        assert_eq!(
            frames::Check::next(&mut author_check).await,
            Some(mellow_wire::frames::Reply::Frame {
                run: author_run,
                seq: 1,
                viewer: viewer_d,
            })
        );
        report_from(viewer_d, 4, 5);
        assert_eq!(
            frames::Check::next(&mut author_check).await,
            Some(mellow_wire::frames::Reply::Frame {
                run: author_run,
                seq: 4,
                viewer: viewer_d,
            })
        );
        report_from(viewer_d, 5, 5);
        assert_eq!(
            frames::Check::next(&mut author_check).await,
            Some(mellow_wire::frames::Reply::Frame {
                run: author_run,
                seq: 5,
                viewer: viewer_d,
            })
        );
        frames::receive(
            &mut author_check,
            &relay.frames,
            mellow_wire::frames::Request::Stop,
            stream,
            author,
            5,
        );
        assert!(author_check.is_none());
    }
}
