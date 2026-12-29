//! Race only the TCP handshake. A lost SYN can otherwise cost a full
//! second on resume. No credentials, TLS or HTTP go to the spare socket.
use std::{io, net::SocketAddr, time::Duration};
use tokio::{
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tokio_tungstenite::tungstenite::http::Uri;

const STAGGER: Duration = Duration::from_millis(250);

pub(super) async fn tcp(uri: &Uri) -> io::Result<TcpStream> {
    let bad_address = || io::Error::from(io::ErrorKind::InvalidInput);
    let host = uri.host().ok_or_else(bad_address)?;
    let default = match uri.scheme_str() {
        Some("ws") => 80,
        Some("wss") => 443,
        _ => return Err(bad_address()),
    };
    let port = uri.port_u16().unwrap_or(default);
    // Keep brackets on literal IPv6 addresses. Resolve once for both attempts.
    let mut resolved = lookup_host(format!("{host}:{port}")).await?;
    let first = resolved.next().ok_or_else(bad_address)?;
    let mut rest: Vec<_> = resolved.filter(|ip| *ip != first).collect();
    prefer_alternate(first, &mut rest);
    let backup = if rest.is_empty() {
        std::slice::from_ref(&first)
    } else {
        rest.as_slice()
    };
    let stream = stagger(
        TcpStream::connect(first),
        TcpStream::connect(backup),
        rest.is_empty(),
    )
    .await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

// Keep the resolver's first choice. Try the other family next, if available.
fn prefer_alternate(first: SocketAddr, rest: &mut [SocketAddr]) {
    if let Some(i) = rest.iter().position(|ip| ip.is_ipv4() != first.is_ipv4()) {
        rest[..=i].rotate_right(1);
    }
}

async fn stagger<T>(
    primary: impl Future<Output = io::Result<T>>,
    backup: impl Future<Output = io::Result<T>>,
    same_address: bool,
) -> io::Result<T> {
    tokio::pin!(primary, backup);
    match timeout(STAGGER, &mut primary).await {
        Ok(Err(_)) if !same_address => return backup.await,
        Ok(result) => return result,
        Err(_) => {}
    }
    // A failure on one route doesn't rule out the other. Dropping the
    // pending future cancels its dial before the caller starts TLS.
    tokio::select! {
        biased;
        result = &mut primary => if result.is_ok() { result } else { backup.await },
        result = &mut backup => if result.is_ok() { result } else { primary.await },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[test]
    fn other_family_first_preserves_the_rest() {
        let v6 = "[::1]:443".parse().unwrap();
        let other_v6 = "[::2]:443".parse().unwrap();
        let v4 = "127.0.0.1:443".parse().unwrap();
        let other_v4 = "127.0.0.2:443".parse().unwrap();
        let mut rest = [other_v6, v4, other_v4];
        prefer_alternate(v6, &mut rest);
        assert_eq!(rest, [v4, other_v6, other_v4]);
        prefer_alternate(other_v4, &mut rest);
        assert_eq!(rest, [other_v6, v4, other_v4]);
    }

    #[tokio::test]
    async fn fast_route_never_opens_a_second_socket() {
        let result = stagger(ready(Ok(5)), async { panic!() }, false)
            .await
            .unwrap();
        assert_eq!(result, 5);
        let refused = || ready(Err(io::ErrorKind::ConnectionRefused.into()));
        assert!(
            stagger::<()>(refused(), async { panic!() }, true)
                .await
                .is_err()
        );
        stagger(refused(), ready(Ok(())), false).await.unwrap();
    }

    #[tokio::test]
    async fn stalled_handshake_is_cancelled_when_the_spare_wins() {
        let (guard, mut receiver) = tokio::sync::oneshot::channel::<()>();
        let stalled = async move {
            let _guard = guard;
            pending().await
        };
        let spare = async {
            assert_eq!(
                receiver.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            );
            Ok(7)
        };
        assert_eq!(stagger(stalled, spare, true).await.unwrap(), 7);
        assert!(receiver.await.is_err());
    }

    #[tokio::test]
    async fn losing_route_cannot_cancel_a_viable_connection() {
        let (start, wait) = tokio::sync::oneshot::channel();
        let primary = async {
            wait.await.unwrap();
            Ok(7)
        };
        let spare = async {
            start.send(()).unwrap();
            Err(io::ErrorKind::ConnectionRefused.into())
        };
        assert_eq!(stagger(primary, spare, false).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn literal_loopback_uses_the_supplied_port() {
        for bind in ["127.0.0.1:0", "[::1]:0"] {
            let listener = match tokio::net::TcpListener::bind(bind).await {
                Ok(listener) => listener,
                Err(_) if bind.starts_with('[') => continue,
                Err(e) => panic!("{e}"),
            };
            let address = listener.local_addr().unwrap();
            let socket = tcp(&format!("ws://{address}/v1/live").parse().unwrap())
                .await
                .unwrap();
            assert!(socket.nodelay().unwrap());
            assert_eq!(socket.peer_addr().unwrap(), address);
        }
    }
}
