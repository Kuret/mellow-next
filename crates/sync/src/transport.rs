use crate::client::{Connection, Profile, Shared};
use anyhow::{Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use mellow_wire::{Id, MAX_FRAME, Reply, Request, Stop, VERSION};
use rand::Rng;
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::{
    net::TcpStream,
    sync::watch,
    time::{sleep, timeout},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{
        Error, Message, client::IntoClientRequest, http::header::AUTHORIZATION,
        protocol::WebSocketConfig,
    },
};
use url::Url;

mod join;
pub use join::join_trial;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const IO: Duration = Duration::from_secs(10);

pub fn validate_endpoint(endpoint: &str) -> Result<()> {
    let url = Url::parse(endpoint)?;
    let local = matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback());
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/v1/live"
            && (url.scheme() == "wss" || (local && url.scheme() == "ws")),
        "Use WSS or a numeric loopback address for local tests."
    );
    Ok(())
}

pub async fn run(shared: Arc<Shared>, profile: Profile, mut online: watch::Receiver<bool>) {
    let mut wait = 100;
    loop {
        if !*online.borrow_and_update() {
            shared.status(Connection::Offline);
            if online.changed().await.is_err() {
                return;
            }
            wait = 100;
            continue;
        }
        shared.status(Connection::Connecting);
        let outcome = tokio::select! {
            _ = online.changed() => {
                wait = 100;
                continue;
            }
            outcome = connected(&shared, &profile) => outcome,
        };
        match outcome {
            Ok(reason) => {
                shared.status(Connection::Paused(reason));
                if online.changed().await.is_err() {
                    return;
                }
            }
            Err(_) => {
                if shared.view.borrow().connection == Connection::Connected {
                    wait = 100;
                }
                shared.status(Connection::Retrying);
                let jitter = rand::thread_rng().gen_range(0..=wait / 3);
                tokio::select! {
                    _ = sleep(Duration::from_millis(wait + jitter)) => wait = (wait * 2).min(10_000),
                    _ = online.changed() => wait = 100,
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

// Keep the number of unacknowledged writes bounded. In particular a long offline
// queue must not deadlock a peer which is sending us the committed entries.
async fn pump(
    socket: &mut Socket,
    shared: &Shared,
    sent: &mut u64,
    in_flight: &mut BTreeSet<Id>,
) -> Result<()> {
    if in_flight.len() >= 32 {
        return Ok(());
    }
    let pending = shared
        .db
        .lock()
        .unwrap()
        .pending_after(*sent, (32 - in_flight.len()) as i64)?;
    for envelope in pending {
        *sent = envelope.header.counter;
        in_flight.insert(envelope.header.op);
        send(socket, Request::Push(envelope)).await?;
    }
    Ok(())
}

async fn connect(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
) -> Result<Option<Socket>> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME))
        .write_buffer_size(0);
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(rustls::RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ))
    .with_no_client_auth();
    match timeout(
        IO,
        connect_async_tls_with_config(
            request,
            Some(config),
            true,
            Some(Connector::Rustls(Arc::new(tls))),
        ),
    )
    .await?
    {
        Ok((socket, _)) => Ok(Some(socket)),
        Err(Error::Http(response)) if matches!(response.status().as_u16(), 401 | 403) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

async fn connected(shared: &Shared, profile: &Profile) -> Result<Stop> {
    let mut request = profile.endpoint.as_str().into_client_request()?;
    let mut auth = format!("Bearer {}", profile.token)
        .parse::<tokio_tungstenite::tungstenite::http::HeaderValue>()?;
    auth.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, auth);
    let Some(mut socket) = connect(request).await? else {
        return Ok(Stop::Access);
    };
    // Ask for one overlapping entry. A restored relay can have exactly the
    // old identity and length but a different edit at our last durable cursor.
    // Verify the complete saved envelope before replay, including while locked.
    let cursor = shared.db.lock().unwrap().received();
    let mut verify_tip = cursor != 0;
    let mut outgoing = shared.outgoing.subscribe();
    let stream = profile.binding.stream;
    let follow = match shared.parent {
        Some(parent) => Request::FollowSpace {
            version: VERSION,
            parent,
            stream,
            cursor: cursor.saturating_sub(1),
            create: cursor == 0,
        },
        None => Request::Follow {
            version: VERSION,
            stream,
            cursor: cursor.saturating_sub(1),
        },
    };
    send(&mut socket, follow).await?;
    let mut ready = false;
    let mut sent = 0;
    let mut in_flight = BTreeSet::new();
    let deadline = sleep(IO);
    tokio::pin!(deadline);
    // ready_chunks returns a single frame immediately on an idle connection.
    // It never waits for a second edit or a timer to fill a batch.
    let mut socket = socket.ready_chunks(64);
    loop {
        let messages = tokio::select! {
            _ = &mut deadline => bail!("No heartbeat."),
            _ = outgoing.changed(), if ready => {
                pump(socket.get_mut(), shared, &mut sent, &mut in_flight).await?;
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
                    Ok(Message::Close(_)) => Some(Err(anyhow::anyhow!("Connection closed."))),
                    Err(error) => Some(Err(error.into())),
                    _ => None,
                })
                .peekable();
        let mut refill = false;
        while let Some(reply) = replies.next() {
            deadline.as_mut().reset(tokio::time::Instant::now() + IO);
            match reply? {
                Reply::Stop(reason) => return Ok(reason),
                Reply::Watermark { stream, head } => {
                    if stream != profile.binding.stream {
                        return Ok(Stop::WrongStream);
                    }
                    let db = shared.db.lock().unwrap();
                    if verify_tip || db.check_head(stream, head).is_err() {
                        return Ok(Stop::Rollback);
                    }
                    ensure!(db.received() == head, "Missing entries.");
                    refill |= !ready;
                    ready = true;
                    shared.status(Connection::Connected);
                }
                Reply::Entry(entry) => {
                    if verify_tip {
                        if entry.seq != cursor || shared.receive(&[entry]).is_err() {
                            return Ok(Stop::Rollback);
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
                    let mut through = shared.db.lock().unwrap().received();
                    for entry in &group {
                        if entry.envelope.header.version != VERSION {
                            return Ok(Stop::Unsupported);
                        }
                        ensure!(entry.seq <= through + 1, "Missing entry.");
                        through = through.max(entry.seq);
                    }
                    if shared.receive(&group).is_err() {
                        return Ok(Stop::Invalid);
                    }
                    // A missing receipt must not stall the rest of the outbox.
                    for entry in group {
                        let header = entry.envelope.header;
                        if header.author == profile.binding.device {
                            refill |= in_flight.remove(&header.op);
                        }
                    }
                }
                Reply::Receipt { op, seq } => {
                    let db = shared.db.lock().unwrap();
                    if in_flight.remove(&op) {
                        if db.receipt(op, seq).is_err() {
                            return Ok(Stop::Invalid);
                        }
                        refill = true;
                    } else if !db.matches_receipt(op, seq)? {
                        return Ok(Stop::Invalid);
                    }
                }
            }
        }
        if refill && in_flight.len() < 16 {
            pump(socket.get_mut(), shared, &mut sent, &mut in_flight).await?;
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
