//! Best-effort transfers on a short-lived personal socket. A failed
//! transfer must not interrupt a live connection or delay an edit.
use super::{
    Connection, Duration, Message, Profile, Shared, Socket, authenticated, sleep, timeout,
};
use crate::health::{CATCH_UP, CatchUp};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use mellow_wire::{
    Entry, Envelope, Seq,
    checkpoint::{CHUNK, INTERVAL, PATH, Point, RESUME, Reply, Request, VERSION, valid_length},
    devices::Revision,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const IDLE: Duration = Duration::from_millis(450);
const TRANSFER: Duration = Duration::from_secs(30);

async fn request(profile: &Profile, request: Request) -> Result<Socket> {
    let mut socket = authenticated(&profile.endpoint, PATH, &profile.token)
        .await?
        .context("Device relay unavailable.")?;
    socket
        .send(Message::Text(serde_json::to_string(&request)?.into()))
        .await?;
    Ok(socket)
}

async fn reply(socket: &mut Socket) -> Result<Reply> {
    let Some(Ok(Message::Text(body))) = socket.next().await else {
        bail!("Connection closed.")
    };
    Ok(serde_json::from_slice(body.as_bytes())?)
}

async fn offer(shared: &Arc<Shared>, profile: &Profile) -> Result<(Revision, Seq)> {
    let weak = Arc::downgrade(shared);
    let (point, sealed) = tokio::task::spawn_blocking(move || {
        weak.upgrade().context("Storage unavailable.")?.seal_join()
    })
    .await??;
    let mark = (point.revision, point.seq);
    let mut socket = request(
        profile,
        Request::Publish {
            point,
            bytes: u32::try_from(sealed.len())?,
        },
    )
    .await?;
    match reply(&mut socket).await? {
        Reply::Send => (),
        Reply::Replay => return Ok(mark),
        _ => bail!("Unexpected checkpoint reply."),
    }
    for bytes in sealed.as_bytes().chunks(CHUNK) {
        socket.send(Message::Binary(bytes.to_vec().into())).await?;
    }
    match reply(&mut socket).await? {
        Reply::Stored | Reply::Replay => Ok(mark),
        _ => bail!("Unexpected checkpoint reply."),
    }
}

/// The relay advertises its cache on the first watermark. Avoid sealing
/// the full model on every launch or contacting a missing route on an
/// older relay. A key rotation clears the cache before clients reconnect.
pub(super) async fn publish(
    shared: &Arc<Shared>,
    profile: &Profile,
    cached: &std::sync::OnceLock<Seq>,
) {
    let Some(account) = shared.account.get() else {
        return;
    };
    let mut last: Option<(Revision, Seq)> = None;
    let mut state = shared.view.subscribe();
    loop {
        let delay = {
            let view = state.borrow_and_update();
            let ready = view.connection == Connection::Connected
                && view.model.is_some()
                && view.pending == 0
                && view.applied == view.received
                && cached
                    .get()
                    .is_some_and(|seq| view.received >= seq.saturating_add(INTERVAL))
                && last.is_none_or(|(r, seq)| {
                    r != account.history().revision()
                        || view.received >= seq.saturating_add(INTERVAL)
                });
            ready.then(|| IDLE.saturating_sub(view.changed_at.elapsed()))
        };
        match delay {
            Some(duration) if duration.is_zero() => {
                match timeout(TRANSFER, offer(shared, profile)).await {
                    Ok(Ok(mark)) => last = Some(mark),
                    _ => sleep(Duration::from_secs(60)).await,
                }
            }
            Some(duration) => sleep(duration).await,
            None => {
                if state.changed().await.is_err() {
                    return;
                }
            }
        }
    }
}
// Dropping this attempt on airplane mode, shutdown or a reconnect has to
// cancel a worker even if it is already verifying a large snapshot.
struct Attempt(Arc<AtomicBool>);
impl Drop for Attempt {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) fn capability(shared: &Shared, after: Seq) -> Option<u16> {
    let view = shared.view.borrow();
    // Continue an interrupted replay from its durable cursor. The
    // checkpoint path needs the original visible model for undo.
    if view.model.is_none()
        || view.replaying
        || view.held.is_some()
        || view.received != after
        || view.applied != after
    {
        return None;
    }
    if after == 0 {
        return (view.pending == 0).then_some(VERSION);
    }
    // A very large local import already needs a full rebase. Don't copy
    // an unbounded outbox or keep local input waiting behind a transfer.
    (view.pending <= INTERVAL as usize).then_some(RESUME)
}

struct Transfer {
    point: Point,
    tip: Envelope,
    body: String,
    overlap: Option<Entry>,
}

async fn fetch(
    profile: &Profile,
    revision: Revision,
    after: Seq,
    catch_up: &CatchUp<'_>,
) -> Result<Transfer> {
    let stream = profile.binding.stream;
    let (mut socket, overlap, header) = timeout(Duration::from_secs(3), async {
        let load = if after == 0 {
            Request::Load {
                stream,
                revision,
                version: VERSION,
            }
        } else {
            Request::Resume {
                stream,
                revision,
                after,
                version: RESUME,
            }
        };
        let mut socket = request(profile, load).await?;
        let overlap = if after == 0 {
            None
        } else {
            let Reply::Overlap(entry) = reply(&mut socket).await? else {
                bail!("Missing last saved edit.")
            };
            ensure!(entry.seq == after && entry.envelope.header.stream == stream);
            Some(*entry)
        };
        let header = reply(&mut socket).await?;
        Ok::<_, anyhow::Error>((socket, overlap, header))
    })
    .await??;
    let Reply::Found { point, bytes, tip } = header else {
        bail!("No checkpoint.")
    };
    ensure!(
        valid_length(bytes)
            && point.seq >= after.saturating_add(INTERVAL)
            && point.matches(&tip)
            && point.stream == stream
            && point.revision == revision
            && point.author != profile.binding.device
            && tip.header.author != profile.binding.device
    );
    let mut payload = Vec::with_capacity(bytes as usize);
    while payload.len() < bytes as usize {
        let Some(Ok(Message::Binary(data))) = socket.next().await else {
            bail!("Connection closed.")
        };
        ensure!(data.len() == CHUNK.min(bytes as usize - payload.len()));
        payload.extend_from_slice(&data);
        catch_up.advanced();
    }
    Ok(Transfer {
        point,
        tip: *tip,
        body: String::from_utf8(payload)?,
        overlap,
    })
}

pub(super) async fn join(
    shared: &Arc<Shared>,
    profile: &Profile,
    after: Seq,
    catch_up: &CatchUp<'_>,
) -> Result<()> {
    let Some(account) = shared.account.get() else {
        return Ok(());
    };
    let mut outgoing = shared.outgoing.subscribe();
    if capability(shared, after).is_none() {
        return Ok(());
    }
    let revision = account.history().revision();
    let Transfer {
        point,
        tip,
        body,
        overlap,
    } = tokio::select! {
        _=outgoing.changed()=> return Ok(()),
        result=timeout(TRANSFER,fetch(profile,revision,after,catch_up))=>result??,
    };
    let weak = Arc::downgrade(shared);
    let attempt = Attempt(Arc::new(AtomicBool::new(true)));
    let active = attempt.0.clone();
    let install = tokio::task::spawn_blocking(move || {
        weak.upgrade()
            .context("Storage unavailable.")?
            .install_join(point, tip, body, overlap, || active.load(Ordering::Acquire))
    });
    tokio::pin!(install);
    loop {
        tokio::select! {
            result = &mut install => return result?,
            // Verifying needs no network. A redial would discard the download.
            _ = sleep(CATCH_UP / 2) => catch_up.advanced(),
        }
    }
}
/// Keep the optimization optional. A failed save retries after more edits,
/// never in a tight loop on a full disk or at every heartbeat.
pub(super) async fn save_local(shared: &Arc<Shared>) {
    let mut state = shared.view.subscribe();
    let mut through = 0u64;
    loop {
        let (applied, delay) = {
            let view = state.borrow_and_update();
            let ready = view.model.is_some() && view.applied >= through.saturating_add(INTERVAL);
            (
                view.applied,
                ready.then(|| Duration::from_secs(2).saturating_sub(view.changed_at.elapsed())),
            )
        };
        match delay {
            Some(duration) if duration.is_zero() => {
                let weak = Arc::downgrade(shared);
                through = tokio::task::spawn_blocking(move || {
                    weak.upgrade().and_then(|s| s.checkpoint_progress().ok())
                })
                .await
                .ok()
                .flatten()
                .unwrap_or(applied);
            }
            Some(duration) => sleep(duration).await,
            None => {
                if state.changed().await.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Binding, Key, health::Monitor};
    use mellow_model::Id;
    use std::time::SystemTime;
    use tokio_tungstenite::accept_async;

    #[tokio::test]
    async fn a_downloaded_chunk_counts_as_progress_only_while_its_socket_lives() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = mellow_wire::Stream {
            server: Id::new_v4(),
            epoch: Id::new_v4(),
            scope: Id::new_v4(),
        };
        let profile = Profile {
            endpoint: format!("ws://{}/v1/live", listener.local_addr().unwrap()),
            token: Key::generate().encode(),
            key: String::new(),
            binding: Binding {
                device: Id::new_v4(),
                stream,
            },
        };
        let point = Point {
            version: VERSION,
            stream,
            seq: INTERVAL,
            op: Id::new_v4(),
            author: Id::new_v4(),
            revision: Revision::default(),
        };
        let header = mellow_wire::Header {
            version: mellow_wire::VERSION,
            author: point.author,
            stream,
            op: point.op,
            counter: 1,
        };
        let found = Reply::Found {
            point,
            bytes: (CHUNK + 54) as u32,
            tip: Box::new(Envelope {
                header,
                sealed: String::new(),
            }),
        };
        let monitor = Monitor::default();
        let advancing = || monitor.catching_up(SystemTime::now());
        let relay = async {
            let mut peer = accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            peer.next().await.unwrap().unwrap();
            let found = serde_json::to_string(&found).unwrap();
            peer.send(Message::Text(found.into())).await.unwrap();
            assert!(!advancing());
            peer.send(Message::Binary(vec![b' '; CHUNK].into()))
                .await
                .unwrap();
            while !advancing() {
                sleep(Duration::from_millis(1)).await;
            }
            peer.send(Message::Binary(vec![b' '; 54].into()))
                .await
                .unwrap();
        };
        let download = async {
            let socket = monitor.catch_up();
            fetch(&profile, point.revision, 0, &socket).await.unwrap()
        };
        let (transfer, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(download, relay)
        })
        .await
        .unwrap();
        assert_eq!(transfer.body.len(), CHUNK + 54);
        assert!(!advancing());
    }
}
