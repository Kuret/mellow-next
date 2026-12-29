//! Count just the streams handled by the disposable loopback relay.
//! The observer never stores an address, a message or the timing of a write.
use axum::serve::Listener;
use std::{
    io::{self, Write},
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
};

#[derive(Default)]
struct Totals {
    received: AtomicU64,
    sent: AtomicU64,
    connections: AtomicU64,
    accepted: Mutex<Option<Instant>>,
}

#[derive(Default, Clone)]
pub(crate) struct Traffic(Arc<Totals>);

impl Traffic {
    pub fn listen(&self, listener: TcpListener) -> impl Listener<Addr = SocketAddr> {
        Metered(listener, self.0.clone())
    }

    pub fn measure(
        &self,
        tcp: TcpStream,
    ) -> impl AsyncRead + AsyncWrite + Unpin + Send + 'static + use<> {
        Metered::socket(tcp, &self.0)
    }

    // Only attribute a connection time when a single socket was added.
    pub fn accepted_since(&self, start: Instant, count: u64) -> Option<u128> {
        let last = self.0.accepted.lock().unwrap();
        if self.connections() != count + 1 {
            return None;
        }
        (*last)?
            .checked_duration_since(start)
            .map(|d| d.as_micros())
    }

    pub fn connections(&self) -> u64 {
        self.0.connections.load(Relaxed)
    }

    pub fn report(&self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        writeln!(
            out,
            "Traffic {} {} {}",
            self.0.received.load(Relaxed),
            self.0.sent.load(Relaxed),
            self.0.connections.load(Relaxed),
        )?;
        out.flush()
    }
}

struct Metered<T>(T, Arc<Totals>);

impl Metered<TcpStream> {
    fn socket(tcp: TcpStream, stats: &Arc<Totals>) -> Self {
        let mut last = stats.accepted.lock().unwrap();
        *last = Some(Instant::now());
        stats.connections.fetch_add(1, Relaxed);
        Metered(tcp, stats.clone())
    }
}

impl Listener for Metered<TcpListener> {
    type Io = Metered<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (tcp, addr) = Listener::accept(&mut self.0).await;
        let _ = tcp.set_nodelay(true);
        (Metered::socket(tcp, &self.1), addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Metered<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let filled = buf.filled().len();
        let state = Pin::new(&mut self.0).poll_read(cx, buf);
        if state.is_ready() {
            self.1
                .received
                .fetch_add((buf.filled().len() - filled) as u64, Relaxed);
        }
        state
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Metered<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let state = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = state {
            self.1.sent.fetch_add(n as u64, Relaxed);
        }
        state
    }

    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let state = Pin::new(&mut self.0).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = state {
            self.1.sent.fetch_add(n as u64, Relaxed);
        }
        state
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn time_first_accept_only_during_an_unambiguous_reconnect() -> io::Result<()> {
        let stats = Traffic::default();
        let mut listener = stats.listen(TcpListener::bind("127.0.0.1:0").await?);
        let addr = listener.local_addr()?;
        let start = Instant::now();
        assert_eq!(stats.accepted_since(start, 0), None);
        for n in 0..2 {
            let _sender = TcpStream::connect(addr).await?;
            let _reader = listener.accept().await;
            assert!(stats.accepted_since(start, n).is_some());
        }
        assert_eq!(stats.accepted_since(start, 0), None);
        assert_eq!(stats.accepted_since(Instant::now(), 1), None);
        Ok(())
    }

    #[tokio::test]
    async fn counts_completed_bytes_once_across_partial_reads_and_writes() -> io::Result<()> {
        let stats = Traffic::default();
        for n in 1..=2 {
            let (left, mut peer) = tokio::io::duplex(3);
            let mut socket = Metered(left, stats.0.clone());
            let mut out = vec![];
            let exchange = async {
                let parts = [io::IoSlice::new(b"12"), io::IoSlice::new(b"345678")];
                let wrote = socket.write_vectored(&parts).await?;
                assert!((1..=3).contains(&wrote));
                socket.write_all(&b"12345678"[wrote..]).await?;
                socket.shutdown().await?;
                socket.read_to_end(&mut out).await
            };
            let reply = async {
                let mut input = vec![];
                peer.read_to_end(&mut input).await?;
                assert_eq!(input, b"12345678");
                peer.write_all(b"reply").await?;
                peer.shutdown().await
            };
            tokio::try_join!(exchange, reply)?;
            assert_eq!(out, b"reply");
            assert_eq!(stats.0.received.load(Relaxed), n * 5);
            assert_eq!(stats.0.sent.load(Relaxed), n * 8);
        }
        Ok(())
    }
}
