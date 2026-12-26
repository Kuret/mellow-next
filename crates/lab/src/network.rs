//! Delay the actual WebSocket byte streams on loopback. Queuing each chunk
//! independently allows several writes to be in flight in either direction.
use anyhow::{Result, ensure};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::{
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::{JoinHandle, JoinSet},
    time::{Instant, sleep_until},
};

pub struct Link {
    pub address: SocketAddr,
    bytes: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Link {
    pub async fn start(server: SocketAddr, rtt_ms: u64) -> Result<Self> {
        ensure!(
            server.ip().is_loopback() && (1..=2000).contains(&rtt_ms),
            "Use a local relay and a simulated round trip of 1 to 2000 ms."
        );
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let bytes = Arc::new(AtomicU64::default());
        let counter = bytes.clone();
        let task = tokio::spawn(async move {
            let mut active = JoinSet::new();
            let mut next = 0;
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((peer, _)) = accepted else { return };
                        let count = counter.clone();
                        let seed = next;
                        next += 2;
                        active.spawn(async move {
                            let upstream = TcpStream::connect(server).await?;
                            upstream.set_nodelay(true)?;
                            peer.set_nodelay(true)?;
                            let (from_peer, to_peer) = peer.into_split();
                            let (from_server, to_server) = upstream.into_split();
                            tokio::try_join!(
                                forward(from_peer, to_server, rtt_ms, seed, &count),
                                forward(from_server, to_peer, rtt_ms, seed + 1, &count),
                            )?;
                            io::Result::Ok(())
                        });
                    }
                    Some(_) = active.join_next(), if !active.is_empty() => {}
                }
            }
        });
        Ok(Self {
            address,
            bytes,
            task,
        })
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
}

async fn forward(
    mut source: impl AsyncRead + Unpin,
    mut destination: impl AsyncWrite + Unpin,
    rtt_ms: u64,
    seed: u64,
    count: &AtomicU64,
) -> io::Result<()> {
    let (queue, mut chunks) = mpsc::channel::<(Instant, Vec<u8>)>(128);
    let read = async move {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut buffer = [0; 8192];
        loop {
            let size = source.read(&mut buffer).await?;
            if size == 0 {
                return Ok(());
            }
            // 1/3 to 1/2 of the configured RTT per leg. FIFO delivery preserves TCP order.
            let delay = Duration::from_micros(rng.gen_range(rtt_ms * 1000 / 3..=rtt_ms * 500));
            if queue
                .send((Instant::now() + delay, buffer[..size].to_vec()))
                .await
                .is_err()
            {
                return Ok(());
            }
        }
    };
    let write = async move {
        while let Some((at, chunk)) = chunks.recv().await {
            sleep_until(at).await;
            destination.write_all(&chunk).await?;
            count.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        }
        destination.shutdown().await
    };
    tokio::try_join!(read, write)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn delayed_pipe_keeps_the_whole_stream_in_order_through_eof() {
        let bytes: Vec<u8> = (0..=255).cycle().take(100_000).collect();
        let (mut client, incoming) = tokio::io::duplex(128);
        let (outgoing, mut server) = tokio::io::duplex(256);
        let count = AtomicU64::default();
        let mut received = vec![];
        let send = async {
            client.write_all(&bytes).await?;
            client.shutdown().await
        };
        let started = Instant::now();
        tokio::try_join!(
            send,
            forward(incoming, outgoing, 12, 42, &count),
            server.read_to_end(&mut received)
        )
        .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(4));
        assert_eq!(received, bytes);
        assert_eq!(count.load(Ordering::Relaxed), bytes.len() as u64);
    }
}
