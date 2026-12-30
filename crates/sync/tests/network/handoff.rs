use super::*;
use futures_util::{SinkExt, StreamExt};
use mellow_sync::Replica;
use mellow_wire::{Entry, Reply, Request, Stream};
use tokio::net::TcpStream;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Peer = WebSocketStream<TcpStream>;

struct Link {
    client: Client,
    listener: TcpListener,
    stream: Stream,
    key: String,
    _profile: tempfile::TempDir,
}

impl Link {
    async fn start() -> Self {
        let root = tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = Stream {
            server: Id::new_v4(),
            epoch: Id::new_v4(),
            scope: Id::new_v4(),
        };
        let key = Key::generate().encode();
        let profile = Profile {
            endpoint: format!("ws://{}/v1/live", listener.local_addr().unwrap()),
            token: Key::generate().encode(),
            key: key.clone(),
            binding: Binding {
                device: Id::new_v4(),
                stream,
            },
        };
        Self {
            client: Client::start(&root.path().join("peer.sqlite"), profile).unwrap(),
            listener,
            stream,
            key,
            _profile: root,
        }
    }

    /// Stop after the request, as a relay that still has entries to replay.
    async fn accept(&self) -> Peer {
        timeout(Duration::from_secs(2), async {
            let (tcp, _) = self.listener.accept().await.unwrap();
            tcp.set_nodelay(true).unwrap();
            let mut socket = accept_async(tcp).await.unwrap();
            assert!(matches!(
                request(&mut socket).await,
                Request::Follow { cursor: 0, .. }
            ));
            socket
        })
        .await
        .expect("waiting for a new connection")
    }

    async fn join(&self) -> Peer {
        let mut socket = self.accept().await;
        self.watermark(&mut socket).await;
        until(&self.client, |s| s.connection == Connection::Connected).await;
        socket
    }

    async fn watermark(&self, socket: &mut Peer) {
        self.head(socket, 0).await;
    }

    async fn head(&self, socket: &mut Peer, head: u64) {
        reply(
            socket,
            Reply::Watermark {
                stream: self.stream,
                head,
                checkpoint: None,
                frames: None,
                frame_counts: None,
                compact: None,
            },
        )
        .await;
    }

    async fn quiet(&self) {
        assert!(
            timeout(Duration::from_millis(180), self.listener.accept())
                .await
                .is_err()
        );
    }

    /// Two edits by another device, as the relay would replay them.
    fn missed(&self) -> [Entry; 2] {
        let binding = Binding {
            device: Id::new_v4(),
            stream: self.stream,
        };
        let key = Key::decode(&self.key).unwrap();
        let mut author = Replica::open(std::path::Path::new(":memory:"), binding, key).unwrap();
        [1, 2].map(|seq| {
            let envelope = author.local(page()).unwrap();
            Entry { seq, envelope }
        })
    }
}

async fn reply(peer: &mut Peer, message: Reply) {
    peer.send(Message::Text(
        serde_json::to_string(&message).unwrap().into(),
    ))
    .await
    .unwrap();
}

async fn request(peer: &mut Peer) -> Request {
    let next = timeout(Duration::from_secs(2), peer.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(next.to_text().unwrap()).unwrap()
}

#[tokio::test]
async fn foreground_keeps_the_socket_if_the_relay_answers() {
    let link = Link::start().await;
    let mut peer = link.join().await;
    for _ in 0..2 {
        link.client.resume_sync();
        assert!(matches!(request(&mut peer).await, Request::Ping));
        link.watermark(&mut peer).await;
    }
    tokio::time::sleep(Duration::from_millis(450)).await;
    link.client.edit(page()).unwrap();
    assert!(matches!(request(&mut peer).await, Request::Push(_)));
    assert_eq!(link.client.snapshot().connection, Connection::Connected);
    link.quiet().await;
}

#[tokio::test]
async fn foreground_replays_an_unconfirmed_edit_on_a_silent_socket() {
    let link = Link::start().await;
    let mut stale = link.join().await;
    let id = link.client.edit(page()).unwrap();
    let Request::Push(first) = request(&mut stale).await else {
        panic!()
    };
    link.client.resume_sync();
    assert!(matches!(request(&mut stale).await, Request::Ping));
    // Keep the original socket open but withhold all replies.
    let mut fresh = link.join().await;
    let Request::Push(envelope) = request(&mut fresh).await else {
        panic!()
    };
    assert_eq!(envelope.header.op, id);
    assert_eq!(first, envelope);
    reply(&mut fresh, Reply::Entry(Entry { seq: 1, envelope })).await;
    until(&link.client, |s| s.applied == 1 && s.pending == 0).await;
    assert_eq!(
        link.client.snapshot().model.as_ref().unwrap().nodes.len(),
        1
    );
}

#[tokio::test]
async fn an_edit_already_waiting_on_the_old_path_does_not_wait_for_another_ping() {
    let link = Link::start().await;
    let mut stale = link.join().await;
    let id = link.client.edit(page()).unwrap();
    assert!(matches!(request(&mut stale).await, Request::Push(_)));
    tokio::time::sleep(Duration::from_millis(320)).await;
    link.client.resume_sync();
    let mut fresh = link.join().await;
    let Request::Push(envelope) = request(&mut fresh).await else {
        panic!()
    };
    assert_eq!(envelope.header.op, id);
    // A stale WebSocket is dropped without sending any more data.
    let last = timeout(Duration::from_secs(2), stale.next()).await.unwrap();
    assert!(!matches!(last, Some(Ok(Message::Text(_)))));
}

#[tokio::test]
async fn route_change_interrupts_a_stalled_handshake_and_a_live_connection() {
    let link = Link::start().await;
    let _stale = timeout(Duration::from_secs(2), link.listener.accept())
        .await
        .unwrap()
        .unwrap();
    link.client.network_changed();
    let _first = link.join().await;
    link.client.network_changed();
    let mut second = link.join().await;
    link.client.edit(page()).unwrap();
    assert!(matches!(request(&mut second).await, Request::Push(_)));
}

#[tokio::test]
async fn lifecycle_events_cannot_override_offline_or_a_relay_stop() {
    let link = Link::start().await;
    let _peer = link.join().await;
    link.client.set_online(false);
    until(&link.client, |s| s.connection == Connection::Offline).await;
    link.client.edit(page()).unwrap();
    link.client.resume_sync();
    link.client.network_changed();
    link.quiet().await;
    assert!(!link.client.network_enabled());
    link.client.set_online(true);
    let mut next = link.join().await;
    reply(&mut next, Reply::Stop(Stop::Access)).await;
    until(&link.client, |s| {
        s.connection == Connection::Paused(Stop::Access)
    })
    .await;
    link.client.network_changed();
    link.client.resume_sync();
    link.quiet().await;
    assert_eq!(link.client.snapshot().pending, 1);
    assert_eq!(
        link.client.snapshot().connection,
        Connection::Paused(Stop::Access)
    );
}

#[tokio::test]
async fn foreground_keeps_a_replay_that_is_still_advancing() {
    let link = Link::start().await;
    let [first, second] = link.missed();
    let mut peer = link.accept().await;
    reply(&mut peer, Reply::Entry(first)).await;
    until(&link.client, |s| s.received == 1).await;
    for _ in 0..2 {
        link.client.resume_sync();
    }
    link.quiet().await;
    assert_eq!(link.client.snapshot().connection, Connection::Connecting);
    reply(&mut peer, Reply::Entry(second)).await;
    link.head(&mut peer, 2).await;
    until(&link.client, |s| {
        s.connection == Connection::Connected && s.applied == 2
    })
    .await;
    link.quiet().await;
}

#[tokio::test]
async fn foreground_redials_a_handshake_or_replay_that_shows_no_fresh_progress() {
    let link = Link::start().await;
    let [first, second] = link.missed();
    let stalled = || async {
        timeout(Duration::from_secs(2), link.listener.accept())
            .await
            .expect("waiting for a redial")
            .unwrap()
    };
    // A cold start has heard nothing on this route yet.
    let _cold = stalled().await;
    link.client.resume_sync();
    let mut closed = link.accept().await;
    reply(&mut closed, Reply::Entry(first.clone())).await;
    until(&link.client, |s| s.received == 1).await;
    // That entry is recent, but it arrived on the socket being replaced.
    link.client.network_changed();
    let _unanswered = stalled().await;
    link.client.resume_sync();
    let mut silent = link.accept().await;
    reply(&mut silent, Reply::Entry(first.clone())).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    link.client.resume_sync();
    let mut peer = link.accept().await;
    for entry in [first, second] {
        reply(&mut peer, Reply::Entry(entry)).await;
    }
    link.head(&mut peer, 2).await;
    until(&link.client, |s| {
        s.connection == Connection::Connected && s.applied == 2
    })
    .await;
}
