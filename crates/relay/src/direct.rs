//! Private WebSocket API on a dedicated mutual TLS port. Only the local TLS
//! acceptor can attach a Peer. A reverse proxy must pass the TCP stream intact.
use crate::{Log, Peer, bound_router};
use anyhow::{Result, ensure};
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use mellow_wire::{
    direct::{Identity, device},
    link::Transport,
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

const SETUP_TIMEOUT: Duration = Duration::from_secs(8);
const TOTAL: usize = 256;
const PENDING: usize = 32;
const PER_SOURCE: usize = 12;
const STARTS: usize = 128;
const SOURCE_STARTS: usize = 48;

struct Budget {
    epoch: Instant,
    starts: usize,
    sources: HashMap<IpAddr, (usize, Arc<Semaphore>)>,
    pending: Arc<Semaphore>,
    total: Arc<Semaphore>,
}

struct Lease {
    _pending: OwnedSemaphorePermit,
    _source: OwnedSemaphorePermit,
    total: OwnedSemaphorePermit,
}

impl Budget {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            starts: 0,
            sources: HashMap::new(),
            pending: Arc::new(Semaphore::new(PENDING)),
            total: Arc::new(Semaphore::new(TOTAL)),
        }
    }

    // Count IPv6 addresses within the same /64 together. Keep only sources
    // active in this second or with a pending handshake. Never queue a socket.
    fn admit(&mut self, ip: IpAddr, now: Instant) -> Option<Lease> {
        if now.duration_since(self.epoch) >= Duration::from_secs(1) {
            self.epoch = now;
            self.starts = 0;
            self.sources.retain(|_, (count, available)| {
                *count = 0;
                available.available_permits() != PER_SOURCE
            });
        }
        if self.starts >= STARTS {
            return None;
        }
        let total = self.total.clone().try_acquire_owned().ok()?;
        let pending = self.pending.clone().try_acquire_owned().ok()?;
        let source = match ip.to_canonical() {
            IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into()),
            v4 => v4,
        };
        let (count, available) = self
            .sources
            .entry(source)
            .or_insert_with(|| (0, Arc::new(Semaphore::new(PER_SOURCE))));
        if *count >= SOURCE_STARTS {
            return None;
        }
        let limit = available.clone().try_acquire_owned().ok()?;
        *count += 1;
        self.starts += 1;
        Some(Lease {
            _pending: pending,
            _source: limit,
            total,
        })
    }
}

// Track the accepted sockets, upgraded WebSockets and database tasks of
// each TLS identity. A proxy listener has no in-process key transition.
#[derive(Clone, Default)]
pub(super) struct Generation(Option<watch::Receiver<bool>>);

impl Generation {
    pub(super) async fn during(self, work: impl Future) {
        if let Some(mut live) = self.0 {
            tokio::select! {
                biased;
                _ = live.wait_for(|retired| *retired) => {},
                _ = work => {},
            }
        } else {
            work.await;
        }
    }
}

/// Check the identity against durable state before accepting any connection.
/// The direct protocol has no test enrollment, static pages or health route.
pub async fn serve_direct(listener: TcpListener, db: Log, identity: Identity) -> Result<()> {
    serve_direct_until(&listener, db, identity, std::future::pending()).await
}

/// Keep the listener bound across a planned key change. Stop accepting
/// connections, close all old sessions and drain outstanding commits before
/// the caller publishes the new address.
pub async fn serve_direct_until(
    listener: &TcpListener,
    db: Log,
    identity: Identity,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    run(listener, db, identity, stop, std::convert::identity).await
}

/// The lab counts encrypted TCP bytes. Keep the TLS session and the
/// authenticated peer inside the same upgrade path as a normal relay.
#[cfg(feature = "lab")]
pub async fn serve_direct_local<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    listener: TcpListener,
    db: Log,
    identity: Identity,
    measure: impl Fn(TcpStream) -> T,
) -> Result<()> {
    ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "Use a loopback listener for the timing test."
    );
    run(&listener, db, identity, std::future::pending(), measure).await
}

async fn run<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    listener: &TcpListener,
    db: Log,
    identity: Identity,
    stop: impl Future<Output = Result<()>>,
    wrap: impl Fn(TcpStream) -> T,
) -> Result<()> {
    let (retire, live) = watch::channel(false);
    let result = tokio::select! {
        biased;
        result = stop => result,
        result = listen(listener,db,identity,Generation(Some(live)),wrap) => result,
    };
    retire.send_replace(true);
    retire.closed().await;
    result
}

async fn listen<T: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    listener: &TcpListener,
    db: Log,
    identity: Identity,
    generation: Generation,
    wrap: impl Fn(TcpStream) -> T,
) -> Result<()> {
    ensure!(
        db.is_personal() && db.transport()? == Transport::Direct(identity.fingerprint()),
        "The relay identity does not match this database."
    );
    let accept = TlsAcceptor::from(Arc::new(identity.server()?));
    let routes = bound_router(db, None, generation.clone());
    let mut budget = Budget::new();
    loop {
        let (socket, addr) = match listener.accept().await {
            Ok(pair) => pair,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            // A temporarily exhausted socket table should not stop existing sessions.
            Err(e) if matches!(e.raw_os_error(), Some(23 | 24)) => {
                sleep(Duration::from_millis(100)).await;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let Some(lease) = budget.admit(addr.ip(), Instant::now()) else {
            continue;
        };
        if socket.set_nodelay(true).is_err() {
            continue;
        }
        let socket = wrap(socket);
        let accept = accept.clone();
        let routes = routes.clone();
        let live = generation.clone();
        tokio::spawn(async move {
            // One deadline for TLS, headers and upgrade. This future finishes
            // once hyper hands the socket to the bounded session in the router.
            live.during(timeout(
                SETUP_TIMEOUT,
                upgrade(socket, lease, accept, routes),
            ))
            .await;
        });
    }
}

async fn upgrade(
    socket: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    lease: Lease,
    accept: TlsAcceptor,
    routes: Router,
) -> Result<()> {
    let tls = accept.accept(socket).await?;
    let Some(digest) = device(tls.get_ref().1) else {
        return Ok(());
    };
    let peer = Peer {
        digest,
        lease: Some(Arc::new(lease.total)),
    };
    let service = TowerToHyperService::new(routes.layer(Extension(peer)));
    http1::Builder::new()
        .keep_alive(false)
        .max_headers(40)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(tls), service)
        .with_upgrades()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_sources_share_a_bounded_allowance_across_windows() {
        let mut budget = Budget::new();
        let now = Instant::now();
        let leases: Vec<_> = (0..PER_SOURCE)
            .map(|id| {
                budget
                    .admit(format!("2001:db8:1::{id:x}").parse().unwrap(), now)
                    .unwrap()
            })
            .collect();
        let next = now + Duration::from_secs(1);
        let same = "2001:db8:1::abcd".parse().unwrap();
        assert!(budget.admit(same, next).is_none());
        assert!(
            budget
                .admit("2001:db8:2::1".parse().unwrap(), next)
                .is_some()
        );
        drop(leases);
        assert!(budget.admit(same, next).is_some());
    }

    #[test]
    fn failed_attempts_are_bounded_without_unbounded_source_storage() {
        let mut budget = Budget::new();
        let now = Instant::now();
        let ip = "127.0.0.1".parse().unwrap();
        for _ in 0..SOURCE_STARTS {
            drop(budget.admit(ip, now).unwrap());
        }
        assert!(
            budget
                .admit("::ffff:127.0.0.1".parse().unwrap(), now)
                .is_none()
        );
        for i in 1..10000u32 {
            drop(budget.admit(IpAddr::V4(i.into()), now));
        }
        assert!(budget.sources.len() <= STARTS);
        assert!(budget.admit(ip, now + Duration::from_secs(1)).is_some());
        assert_eq!(budget.sources.len(), 1);
    }
}
