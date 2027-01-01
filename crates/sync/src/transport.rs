use crate::client::{Connection, Profile, Shared};
use crate::continuity::Check;
use anyhow::{Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use mellow_wire::{MAX_FRAME, Reply, Request, Stop, VERSION};
use rand::Rng;
use std::{sync::Arc, time::Duration};
use tokio::{
    net::TcpStream,
    sync::watch,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, client_async_tls_with_config,
    tungstenite::{
        Error, Message, client::IntoClientRequest, http::header::AUTHORIZATION,
        protocol::WebSocketConfig,
    },
};

mod checkpoint;
mod dial;
mod join;
mod upload;
mod visits;
pub use join::join_trial;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(super) const IO: Duration = Duration::from_secs(10);
// Allow a 150 ms round trip plus local scheduling and storage work.
pub(super) const WAKE_REPLY: Duration = Duration::from_millis(240);

pub fn validate_endpoint(endpoint: &str) -> Result<()> {
    ensure!(
        mellow_wire::link::valid_endpoint(endpoint),
        "Use WSS or a numeric loopback address for local tests."
    );
    Ok(())
}

pub async fn run(shared: Arc<Shared>, profile: Profile, online: watch::Receiver<bool>) {
    tokio::select! {
        _=checkpoint::save_local(&shared)=>{},
        _=network(shared.clone(),profile,online)=>{},
    }
}

async fn network(shared: Arc<Shared>, mut profile: Profile, mut online: watch::Receiver<bool>) {
    // A locked child inherits its parent's continuity before going online.
    // Wait for that handoff before creating any shared state here.
    while !*online.borrow_and_update() {
        shared.status(Connection::Offline);
        if online.changed().await.is_err() {
            return;
        }
    }
    let continuity = shared.continuity();
    let mut changing = continuity.switching();
    while changing.wait_for(|busy| !*busy).await.is_ok() {
        let _active = continuity.connections.read().await;
        // Changing the pin interrupts every socket, retry delay and paused
        // connection, including the checkpoint publisher on each stream.
        tokio::select! {
            biased;
            _ = changing.changed() => continue,
            _ = active_network(&shared,&mut profile,&mut online) => return,
        }
    }
}

async fn active_network(
    shared: &Arc<Shared>,
    profile: &mut Profile,
    online: &mut watch::Receiver<bool>,
) {
    let mut wait = 100;
    loop {
        if !*online.borrow_and_update() || shared.view.borrow().held.is_some() {
            shared.status(Connection::Offline);
            if online.changed().await.is_err() {
                return;
            }
            wait = 100;
            continue;
        }
        let mut changes = shared.continuity().subscribe();
        let check = *changes.borrow_and_update();
        match check {
            Check::Paused(reason) => {
                shared.status(Connection::Paused(reason));
                if online.changed().await.is_err() {
                    return;
                }
                continue;
            }
            Check::Waiting(cause) if shared.parent.is_some() => {
                shared.monitor.set_interruption(cause);
                shared.status(if cause.is_some() {
                    Connection::Retrying
                } else {
                    Connection::Connecting
                });
                tokio::select! {
                    _ = changes.changed() => (),
                    _ = online.changed() => (),
                }
                continue;
            }
            _ => (),
        }
        let mut route = shared.route.subscribe();
        shared.status(Connection::Connecting);
        if let Some(account) = shared.account.get() {
            profile.endpoint = account.endpoint();
        }
        let cached = std::sync::OnceLock::new();
        let outcome = tokio::select! {
            biased;
            _ = changes.wait_for(|state| matches!(state, Check::Paused(_))) => continue,
            _ = online.changed() => {
                wait = 100;
                continue;
            }
            _ = route.changed() => {
                wait = 100;
                continue;
            }
            outcome = cycle(shared, profile,&cached) => outcome,
            _ = checkpoint::publish(shared, profile, &cached),
                if shared.account.get().is_some() => return,
        };
        match outcome {
            Ok(None) => {
                wait = 100;
                continue;
            }
            Ok(Some(reason)) => {
                shared.stopped(reason);
                shared.status(Connection::Paused(reason));
                if online.changed().await.is_err() {
                    return;
                }
            }
            Err(error) => {
                let cause = shared.monitor.interrupted(&error);
                shared.waiting_for_account(cause);
                if shared.view.borrow().connection == Connection::Connected {
                    wait = 100;
                }
                shared.status(Connection::Retrying);
                let jitter = rand::thread_rng().gen_range(0..=wait / 3);
                tokio::select! {
                    _ = changes.wait_for(|state| matches!(state, Check::Paused(_))) => continue,
                    _ = sleep(Duration::from_millis(wait + jitter)) => wait = (wait * 2).min(10_000),
                    _ = online.changed() => wait = 100,
                    _ = route.changed() => wait = 100,
                }
            }
        }
    }
}

async fn send(socket: &mut Socket, request: Request) -> Result<()> {
    let raw = serde_json::to_string(&request)?;
    timeout(IO, socket.send(Message::Text(raw.into()))).await??;
    Ok(())
}

pub(crate) async fn authenticated(
    endpoint: &str,
    path: &str,
    secret: &str,
) -> Result<Option<Socket>> {
    use mellow_wire::link::{Authentication, Transport};
    use zeroize::Zeroizing;
    let Some(auth) = Transport::parse(endpoint).and_then(|mode| mode.authenticate(secret)) else {
        bail!("The device credential does not match this relay.");
    };
    let mut url = url::Url::parse(endpoint)?;
    url.set_path(path);
    let mut request = url.as_str().into_client_request()?;
    let tls = match auth {
        Authentication::Key { identity, pin } => identity.client(pin)?,
        Authentication::Bearer(token) => {
            let bearer = Zeroizing::new(format!("Bearer {token}"));
            let mut auth = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&bearer)?;
            auth.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, auth);
            proxy_tls()?
        }
    };
    connect(request, tls).await
}

fn proxy_tls() -> Result<rustls::ClientConfig> {
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(rustls::RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ))
    .with_no_client_auth();
    Ok(tls)
}

async fn connect(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
    tls: rustls::ClientConfig,
) -> Result<Option<Socket>> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME))
        .write_buffer_size(16 * 1024);

    let handshake = async {
        let stream = dial::tcp(request.uri()).await?;
        client_async_tls_with_config(
            request,
            stream,
            Some(config),
            Some(Connector::Rustls(Arc::new(tls))),
        )
        .await
    };
    match timeout(IO, handshake).await? {
        Ok((socket, _)) => Ok(Some(socket)),
        Err(Error::Http(response)) if matches!(response.status().as_u16(), 401 | 403) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

async fn cycle(
    shared: &Arc<Shared>,
    profile: &Profile,
    cached: &std::sync::OnceLock<mellow_wire::Seq>,
) -> Result<Option<Stop>> {
    use crate::devices::DeviceError;
    let known = shared.account.get().map(|a| a.history().revision());
    match connected(shared, profile, known, cached).await {
        Ok(Some(Stop::Rekey)) => (),
        Err(error)
            if crate::health::pin_rejected(&error)
                && matches!(
                    mellow_wire::link::Transport::parse(&profile.endpoint),
                    Some(mellow_wire::link::Transport::Direct(_))
                ) =>
        {
            return Ok(Some(Stop::WrongStream));
        }
        result => return result,
    }
    let Some((account, known)) = shared.account.get().zip(known) else {
        return Ok(Some(Stop::Unsupported));
    };
    shared.status(Connection::Connecting);
    match account.refresh_after(known).await {
        Ok(_) => Ok(None),
        Err(DeviceError::Closed) => Ok(Some(Stop::Access)),
        Err(DeviceError::Offline) => bail!("Device relay unavailable."),
        Err(_) => Ok(Some(Stop::Invalid)),
    }
}

// The pre-reconnect model belongs to the unlocked state, never to the
// socket. It survives an interrupted replay but drops on lock or at the
// first verified watermark.
async fn connected(
    shared: &Arc<Shared>,
    profile: &Profile,
    known: Option<mellow_wire::devices::Revision>,
    cached: &std::sync::OnceLock<mellow_wire::Seq>,
) -> Result<Option<Stop>> {
    let catch_up = shared.monitor.catch_up();
    let Some(mut socket) = authenticated(&profile.endpoint, "/v1/live", &profile.token).await?
    else {
        return Ok(Some(Stop::Access));
    };
    // Ask for one overlapping entry. A restored relay can have exactly the
    // old identity and length but a different edit at our last durable cursor.
    // Verify the complete saved envelope before replay, including while locked.
    let mut cursor = shared.db.lock().unwrap().received();
    let mut can_join = known.and_then(|_| checkpoint::capability(shared, cursor));
    let mut verify_tip = cursor != 0;
    let mut outgoing = shared.outgoing.subscribe();
    let mut resumed = shared.resumed.subscribe();
    let mut frames = shared.frames.subscribe();
    let stream = profile.binding.stream;
    let positions = shared.continuity().siblings(stream.scope);
    let follow = if let Some((revision, account)) = known.zip(shared.account.get()) {
        Request::FollowLinked {
            compact: Some(mellow_wire::compact::VERSION),
            version: VERSION,
            parent: shared.parent,
            stream,
            cursor: cursor.saturating_sub(1),
            create: shared.parent.is_some() && cursor == 0,
            revision,
            card: account.card().to_owned(),
            checkpoint: can_join,
            positions,
        }
    } else {
        match shared.parent {
            Some(parent) => Request::FollowSpace {
                compact: Some(mellow_wire::compact::VERSION),
                version: VERSION,
                parent,
                stream,
                cursor: cursor.saturating_sub(1),
                positions,
                create: cursor == 0,
            },
            None => Request::Follow {
                compact: Some(mellow_wire::compact::VERSION),
                version: VERSION,
                stream,
                cursor: cursor.saturating_sub(1),
                positions,
            },
        }
    };
    send(&mut socket, follow).await?;
    let mut ready = false;
    let mut checking_path = false;
    let mut upload = upload::Upload::default();
    let deadline = sleep(IO);
    tokio::pin!(deadline);
    // ready_chunks returns a single frame immediately on an idle connection.
    // It never waits for a second edit or a timer to fill a batch.
    let mut socket = socket.ready_chunks(64);
    loop {
        let messages = tokio::select! {
            _ = &mut deadline => {
                let error = std::io::Error::from(std::io::ErrorKind::TimedOut).into();
                if checking_path {
                    // The probe already gave the old route one round trip
                    // plus slack. Redial once now. A failed new handshake
                    // takes the ordinary retry and backoff path.
                    shared.monitor.interrupted(&error);
                    return Ok(None);
                }
                return Err(error);
            }
            _ = resumed.changed(), if ready => {
                // A suspended client can have an apparently open but dead
                // socket. Ask for the current watermark without waiting for
                // the next three-second heartbeat. Never extend a pending
                // deadline if the OS delivers several foreground events.
                let by = (tokio::time::Instant::now() + WAKE_REPLY)
                    .min(deadline.deadline());
                checking_path = true;
                deadline.as_mut().reset(by);
                if let Ok(result) = tokio::time::timeout_at(by, send(socket.get_mut(), Request::Ping)).await {
                    result?;
                }
                continue;
            }
            _ = frames.changed(), if ready => {
                let request = frames.borrow_and_update().clone();
                if let Some(request) = request {
                    send(socket.get_mut(), Request::Frames(request)).await?;
                }
                continue;
            }
            _ = outgoing.changed(), if ready => {
                upload.pump(socket.get_mut(), shared).await?;
                continue;
            }
            messages = socket.next() => messages,
        };
        let Some(messages) = messages else {
            bail!("Connection closed.")
        };
        let mut replies =
            messages
                .into_iter()
                .filter_map(|message| match message {
                    Ok(Message::Text(body)) => Some(Ok(serde_json::from_str::<Reply>(&body)
                        .unwrap_or(Reply::Stop(Stop::Unsupported)))),
                    Ok(Message::Binary(data)) => Some(Ok(
                        mellow_wire::compact::response(&data).unwrap_or_else(Reply::Stop)
                    )),
                    Ok(Message::Close(_)) => Some(Err(anyhow::anyhow!("Connection closed."))),
                    Err(error) => Some(Err(error.into())),
                    _ => None,
                })
                .peekable();
        let mut refill = false;
        while let Some(reply) = replies.next() {
            let offered = if matches!(reply, Ok(Reply::Frames(_))) {
                None
            } else {
                checking_path = false;
                deadline.as_mut().reset(tokio::time::Instant::now() + IO);
                catch_up.advanced();
                can_join.take()
            };
            match reply? {
                Reply::Frames(message) => {
                    shared.frames.received(message, profile.binding.device);
                    continue;
                }
                Reply::Stop(reason) => return Ok(Some(reason)),
                Reply::Checkpoint { stream, version } => {
                    if offered != Some(version) || stream != profile.binding.stream {
                        return Ok(Some(Stop::Invalid));
                    }
                    // If the transfer is interrupted, unavailable or invalid,
                    // request replay with the original journal overlap. A
                    // newer build's checkpoint is none of these. The log
                    // leads to the same edit, so wait for the update here.
                    if let Err(error) = checkpoint::join(shared, profile, cursor, &catch_up).await
                        && error.is::<crate::NeedsUpdate>()
                    {
                        return Ok(Some(Stop::Unsupported));
                    }
                    cursor = shared.db.lock().unwrap().received();
                    verify_tip = cursor != 0;
                    send(
                        socket.get_mut(),
                        Request::Resume {
                            cursor: cursor.saturating_sub(1),
                        },
                    )
                    .await?;
                    deadline.as_mut().reset(tokio::time::Instant::now() + IO);
                }
                Reply::Watermark {
                    stream,
                    head,
                    checkpoint,
                    frames: capability,
                    frame_counts,
                    compact,
                } => {
                    if stream != profile.binding.stream {
                        return Ok(Some(Stop::WrongStream));
                    }
                    let mut db = shared.db.lock().unwrap();
                    if verify_tip || db.check_head(stream, head).is_err() {
                        return Ok(Some(Stop::Rollback));
                    }
                    ensure!(db.received() == head, "Missing entries.");
                    if !ready {
                        db.replay_view(false);
                        if let Some(seq) = checkpoint.filter(|seq| *seq <= head) {
                            let _ = cached.set(seq);
                        }
                    }
                    drop(db);
                    if !ready {
                        // Only the first verified watermark authorizes binary uploads.
                        // A legacy relay ignores the offer and stays on JSON.
                        upload.compact = compact == Some(mellow_wire::compact::VERSION);
                        shared.frames.connected(
                            capability.filter(|_| shared.parent.is_none()),
                            frame_counts,
                        );
                        shared.verified_account();
                        refill = true;
                        ready = true;
                    }
                    shared.monitor.response(None);
                    shared.status(Connection::Connected);
                }
                Reply::Entry(entry) => {
                    if verify_tip {
                        if entry.seq != cursor {
                            return Ok(Some(Stop::Rollback));
                        }
                        match shared.receive(&mut [entry]) {
                            Ok(()) => (),
                            Err(Stop::Rekey) => return Ok(Some(Stop::Rekey)),
                            Err(_) => return Ok(Some(Stop::Rollback)),
                        }
                        verify_tip = false;
                        continue;
                    }
                    let mut group = vec![entry];
                    while let Some(Ok(Reply::Entry(next))) =
                        replies.next_if(|r| matches!(r, Ok(Reply::Entry(_))))
                    {
                        group.push(next);
                    }
                    let mut through = {
                        let mut db = shared.db.lock().unwrap();
                        if !ready {
                            db.replay_view(true);
                        }
                        db.received()
                    };
                    for entry in &group {
                        if entry.envelope.header.version != VERSION {
                            return Ok(Some(Stop::Unsupported));
                        }
                        ensure!(entry.seq <= through + 1, "Missing entry.");
                        through = through.max(entry.seq);
                    }
                    if let Err(reason) = shared.receive(&mut group) {
                        return Ok(Some(reason));
                    }
                    // A missing receipt must not stall the rest of the outbox.
                    let mut uploaded = None;
                    for entry in group {
                        let header = entry.envelope.header;
                        if header.author == profile.binding.device
                            && let Some(sent) = upload.acknowledge(&header.op)
                        {
                            shared.frames.confirmed(header.op, entry.seq);
                            uploaded = Some(sent);
                            refill = true;
                        }
                    }
                    shared.monitor.response(uploaded);
                }
                Reply::Receipt { op, seq } => {
                    let db = shared.db.lock().unwrap();
                    if let Some(sent) = upload.acknowledge(&op) {
                        if db.receipt(op, seq).is_err() {
                            return Ok(Some(Stop::Invalid));
                        }
                        shared.frames.confirmed(op, seq);
                        shared.monitor.response(Some(sent));
                        refill = true;
                    } else if !db.matches_receipt(op, seq)? {
                        return Ok(Some(Stop::Invalid));
                    }
                }
            }
        }
        if refill && upload.refill() {
            upload.pump(socket.get_mut(), shared).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_cleartext_and_credentials_in_urls_are_rejected() {
        for endpoint in [
            "ws://127.0.0.1:8073/v1/live",
            "ws://[::1]:8073/v1/live",
            "wss://mellow.example/v1/live",
        ] {
            validate_endpoint(endpoint).unwrap();
        }
        for endpoint in [
            "ws://100.64.0.1/v1/live",
            "wss://example.test/v1/live?token=abc",
            "wss://me:password@example.test/v1/live",
            "ws://127.0.0.1.example.org/v1/live",
        ] {
            assert!(validate_endpoint(endpoint).is_err());
        }
    }
}
