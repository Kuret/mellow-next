//! Private WebSocket API on a dedicated mutual TLS port. Only the local TLS
//! acceptor can attach a Peer. A reverse proxy must pass the TCP stream intact.
use crate::{Log, Peer, router};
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
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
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

/// Check the identity against durable state before accepting any connection.
/// The direct protocol has no test enrollment, static pages or health route.
pub async fn serve_direct(listener: TcpListener, db: Log, identity: Identity) -> Result<()> {
    ensure!(
        db.is_personal() && db.transport()? == Transport::Direct(identity.fingerprint()),
        "The relay identity does not match this database."
    );
    let accept = TlsAcceptor::from(Arc::new(identity.server()?));
    let routes = router(db);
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
        let accept = accept.clone();
        let routes = routes.clone();
        tokio::spawn(async move {
            // One deadline for TLS, headers and upgrade. This future finishes
            // once hyper hands the socket to the bounded session in the router.
            let _ = timeout(SETUP_TIMEOUT, upgrade(socket, lease, accept, routes)).await;
        });
    }
}

async fn upgrade(
    socket: TcpStream,
    lease: Lease,
    accept: TlsAcceptor,
    routes: Router,
) -> Result<()> {
    socket.set_nodelay(true)?;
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
