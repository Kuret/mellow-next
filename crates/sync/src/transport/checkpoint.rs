//! Best-effort transfers on a short-lived personal socket. A failed
//! transfer must not interrupt a live connection or delay an edit.
use super::{
    Connection, Duration, Message, Profile, Shared, Socket, authenticated, sleep, timeout,
};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use mellow_wire::{
    Seq,
    checkpoint::{CHUNK, INTERVAL, PATH, Reply, Request},
    devices::Revision,
};
use std::sync::Arc;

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

/// Keep the last offered position across reconnects. A key rotation makes
/// the previous ciphertext obsolete even if no new tabs have been opened.
pub(super) async fn publish(
    shared: &Arc<Shared>,
    profile: &Profile,
    last: &mut Option<(Revision, Seq)>,
) {
    let Some(account) = shared.account.get() else {
        return;
    };
    let mut state = shared.view.subscribe();
    loop {
        let delay = {
            let view = state.borrow_and_update();
            let ready = view.connection == Connection::Connected
                && view.model.is_some()
                && view.pending == 0
                && view.applied == view.received
                && view.received >= INTERVAL
                && last.is_none_or(|(r, seq)| {
                    r != account.history().revision()
                        || view.received >= seq.saturating_add(INTERVAL)
                });
            ready.then(|| IDLE.saturating_sub(view.changed_at.elapsed()))
        };
        match delay {
            Some(duration) if duration.is_zero() => {
                match timeout(TRANSFER, offer(shared, profile)).await {
                    Ok(Ok(mark)) => *last = Some(mark),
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
