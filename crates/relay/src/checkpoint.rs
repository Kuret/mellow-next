//! A single authenticated transfer per connection, independent of live edits.
use super::{
    Duration, IO, Id, MAX_FRAME, Message, Peer, Relay, Response, Result, State, StatusCode,
    WebSocket, WebSocketUpgrade, timeout,
};
use mellow_wire::checkpoint::{CHUNK, RESUME, Reply, Request, VERSION};

pub(super) async fn upgrade(
    State(relay): State<Relay>,
    Peer { digest, lease }: Peer,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    let device = relay
        .with_log(move |db| db.authenticate(&digest))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let slot = relay
        .transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    Ok(ws
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .write_buffer_size(0)
        .on_upgrade(move |mut ws| {
            relay.generation.clone().during(async move {
                let _lease = lease;
                let _slot = slot;
                let _ = timeout(Duration::from_secs(30), transfer(&relay, device, &mut ws)).await;
            })
        }))
}

async fn send(ws: &mut WebSocket, reply: Reply) -> Result<()> {
    let text = serde_json::to_string(&reply)?;
    anyhow::ensure!(text.len() <= MAX_FRAME);
    ws.send(Message::Text(text.into())).await?;
    Ok(())
}

async fn transfer(relay: &Relay, device: Id, ws: &mut WebSocket) -> Result<()> {
    let Some(Ok(Message::Text(text))) = timeout(IO, ws.recv()).await? else {
        return Ok(());
    };
    if text.len() > 1024 {
        return Ok(());
    }
    match serde_json::from_slice(text.as_bytes())? {
        load @ (Request::Load { .. } | Request::Resume { .. }) => {
            let (stream, revision, after) = match load {
                Request::Load {
                    version: VERSION,
                    stream,
                    revision,
                } => (stream, revision, 0),
                Request::Resume {
                    version: RESUME,
                    stream,
                    revision,
                    after,
                } if after > 0 => (stream, revision, after),
                _ => return send(ws, Reply::Replay).await,
            };
            let Some(saved) = relay
                .with_log(move |db| db.load_checkpoint(device, stream, revision, after))
                .await?
            else {
                return send(ws, Reply::Replay).await;
            };
            if let Some(entry) = saved.overlap {
                send(ws, Reply::Overlap(Box::new(entry))).await?;
            }
            send(
                ws,
                Reply::Found {
                    point: saved.point,
                    bytes: saved.sealed.len() as u32,
                    tip: Box::new(saved.tip),
                },
            )
            .await?;
            for chunk in saved.sealed.chunks(CHUNK) {
                if !relay
                    .with_log(move |db| db.checkpoint_access(device, stream, revision))
                    .await?
                {
                    return Ok(());
                }
                ws.send(Message::Binary(chunk.to_vec().into())).await?;
            }
            Ok(())
        }
        Request::Publish { point, bytes }
            if relay
                .with_log(move |db| db.offers_checkpoint(device, point, bytes))
                .await? =>
        {
            send(ws, Reply::Send).await?;
            let mut sealed = Vec::with_capacity(bytes as usize);
            while sealed.len() < bytes as usize {
                let Some(Ok(Message::Binary(chunk))) = timeout(IO, ws.recv()).await? else {
                    return Ok(());
                };
                if chunk.len() != CHUNK.min(bytes as usize - sealed.len())
                    || !chunk
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Ok(());
                }
                sealed.extend_from_slice(&chunk);
            }
            let stored = relay
                .with_log(move |db| db.save_checkpoint(device, point, sealed))
                .await?;
            send(ws, if stored { Reply::Stored } else { Reply::Replay }).await
        }
        _ => send(ws, Reply::Replay).await,
    }
}
