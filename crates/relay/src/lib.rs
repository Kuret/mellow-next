mod log;
pub use log::{Commit, Log, credential_digest};

use anyhow::{Result, anyhow, bail};
use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::get,
};
use mellow_wire::{Entry, Envelope, Id, MAX_FRAME, Reply, Request, Seq, Stop, Stream, VERSION};
use std::sync::{Arc, Mutex};
use tokio::{
    sync::broadcast,
    time::{Duration, interval, timeout},
};

#[derive(Clone)]
struct Relay {
    db: Arc<Mutex<Log>>,
    events: broadcast::Sender<Arc<Entry>>,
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
    let (events, _) = broadcast::channel(128);
    Router::new()
        .route("/v1/live", get(upgrade))
        .with_state(Relay {
            db: Arc::new(Mutex::new(db)),
            events,
            trace,
        })
}

impl Relay {
    async fn with_log<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Log) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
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
    envelope: Envelope,
) -> Result<Result<Seq, Stop>> {
    let op = envelope.header.op;
    let notify = relay.events.clone();
    let trace = relay.trace.clone();
    relay
        .with_log(move |db| {
            let result = db.append(device, stream, envelope)?;
            Ok(result.map(|committed| match committed {
                Commit::Fresh(entry) => {
                    let seq = entry.seq;
                    if let Some(trace) = trace {
                        let _ = trace.try_send(CommitTrace {
                            op,
                            at: std::time::Instant::now(),
                            sealed_bytes: entry.envelope.sealed.len(),
                        });
                    }
                    let _ = notify.send(Arc::new(entry));
                    seq
                }
                Commit::Duplicate(seq) => seq,
            }))
        })
        .await
}

async fn upgrade(
    State(relay): State<Relay>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if headers.contains_key(header::ORIGIN) {
        return Err(StatusCode::FORBIDDEN);
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() == 43)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let digest = credential_digest(token);
    let device = relay
        .with_log(move |db| db.authenticate(&digest))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(ws
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .write_buffer_size(0)
        .on_upgrade(move |mut ws| async move {
            let _ = session(&relay, device, &mut ws).await;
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

async fn catch_up(
    relay: &Relay,
    ws: &mut WebSocket,
    device: Id,
    stream: Stream,
    cursor: &mut Seq,
) -> Result<()> {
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
        for entry in entries {
            *cursor = entry.seq;
            send(ws, &Reply::Entry(entry)).await?;
        }
    }
    send(ws, &Reply::Watermark { stream, head }).await
}

async fn session(relay: &Relay, device: Id, ws: &mut WebSocket) -> Result<()> {
    let Some(Ok(Message::Text(first))) = timeout(IO, ws.recv()).await? else {
        return Ok(());
    };
    let Request::Follow {
        version,
        stream,
        mut cursor,
    } = serde_json::from_str(&first)?
    else {
        return Ok(());
    };
    if version != VERSION {
        return send(ws, &Reply::Stop(Stop::Unsupported)).await;
    }
    // Subscribe before reading the durable head. Duplicates during replay are harmless.
    let mut live = relay.events.subscribe();
    let mut heartbeat = interval(Duration::from_secs(3));
    heartbeat.tick().await;
    catch_up(relay, ws, device, stream, &mut cursor).await?;
    loop {
        tokio::select! {
            msg = ws.recv() => {
                let body = match msg {
                    Some(Ok(Message::Text(body))) => body,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => return Ok(()),
                };
                match serde_json::from_str(&body) {
                    Ok(Request::Push(envelope)) => {
                        let op = envelope.header.op;
                        let result = append(relay, device, stream, envelope).await?;
                        let seq = checked(ws, result).await?;
                        send(ws, &Reply::Receipt { op, seq }).await?;
                    }
                    Ok(Request::Ping) => catch_up(relay, ws, device, stream, &mut cursor).await?,
                    _ => return send(ws, &Reply::Stop(Stop::Invalid)).await,
                }
            }
            event = live.recv() => match event {
                Ok(entry) if entry.envelope.header.stream != stream || entry.seq <= cursor => {}
                Ok(entry) if entry.seq == cursor + 1 => {
                    let seq = entry.seq;
                    let permission = relay.with_log(move |log| log.follow(device, stream, seq)).await?;
                    checked(ws, permission).await?;
                    send(ws, &Reply::Entry((*entry).clone())).await?;
                    cursor = seq;
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    catch_up(relay, ws, device, stream, &mut cursor).await?;
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            _ = heartbeat.tick() => catch_up(relay, ws, device, stream, &mut cursor).await?,
        }
    }
}
