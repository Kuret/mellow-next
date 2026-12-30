use axum::serve::ListenerExt;
use futures_util::{SinkExt, StreamExt};
use mellow_model::{Command, HOME, Id, Placement};
use mellow_relay::{Log, router};
use mellow_sync::{Binding, Client, Connection, Key, Profile, Replica};
use mellow_wire::{Reply, Request, VERSION};
use std::{path::Path, time::Duration};
use tokio::{net::TcpSocket, time::timeout};
use tokio_tungstenite::{
    client_async,
    tungstenite::{Message, client::IntoClientRequest},
};

// Hold one real connection below the capacity of a single catch-up page.
// The stalled subscriber must neither block the writer nor lose the messages
// which later fall out of the relay's bounded live broadcast buffer.
#[tokio::test(flavor = "multi_thread", worker_threads = 5)]
async fn paused_websocket_reader_catches_up_without_delaying_other_peers() {
    const LAST: u64 = 224;
    let dir = tempfile::tempdir().unwrap();
    let mut log = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let stream = log.add_stream().unwrap();
    let key = Key::generate().encode();
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_send_buffer_size(8_192).unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = socket.local_addr().unwrap();
    let listener = socket.listen(16).unwrap();
    let endpoint = format!("ws://{address}/v1/live");
    let mut enroll = || {
        let (device, token) = log.enroll(stream).unwrap();
        Profile {
            endpoint: endpoint.clone(),
            token,
            binding: Binding { device, stream },
            key: key.clone(),
        }
    };
    let (a, b, slow) = (enroll(), enroll(), enroll());
    let server = tokio::spawn(async move {
        axum::serve(
            listener.tap_io(|tcp| tcp.set_nodelay(true).unwrap()),
            router(log),
        )
        .await
        .unwrap()
    });
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(8_192).unwrap();
    let mut request = endpoint.into_client_request().unwrap();
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", slow.token).parse().unwrap(),
    );
    let (mut stalled, _) = client_async(request, socket.connect(address).await.unwrap())
        .await
        .unwrap();
    let follow = Request::Follow {
        version: VERSION,
        stream,
        cursor: 0,
        positions: vec![],
        compact: None,
    };
    stalled
        .send(Message::Text(
            serde_json::to_string(&follow).unwrap().into(),
        ))
        .await
        .unwrap();
    let reply = |msg: Message| serde_json::from_str::<Reply>(msg.to_text().unwrap()).unwrap();
    assert!(matches!(
        reply(stalled.next().await.unwrap().unwrap()),
        Reply::Watermark { head: 0, .. }
    ));

    let writer = Client::start(&dir.path().join("writer.sqlite"), a).unwrap();
    let reader = Client::start(&dir.path().join("reader.sqlite"), b).unwrap();
    let mut changes = reader.subscribe();
    timeout(
        Duration::from_secs(8),
        changes.wait_for(|s| s.connection == Connection::Connected),
    )
    .await
    .unwrap()
    .unwrap();
    let tab = Id::new_v4();
    let mut prior = writer
        .edit(Command::Open {
            id: tab,
            at: Placement::end(HOME),
            title: "Test".into(),
            url: "https://example.test/".into(),
        })
        .unwrap();
    for step in 2..=LAST {
        prior = writer
            .edit(Command::Navigate {
                id: tab,
                prior,
                url: format!("https://example.test/{step}/{}", "x".repeat(2048)),
            })
            .unwrap();
    }
    timeout(
        Duration::from_secs(7),
        changes.wait_for(|s| s.applied == LAST),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reader.snapshot().last_edit, Some(prior));
    assert_eq!(reader.snapshot().conflicts, 0);

    let mut recovered = Replica::open(
        Path::new(":memory:"),
        slow.binding,
        Key::decode(&key).unwrap(),
    )
    .unwrap();
    timeout(Duration::from_secs(12), async {
        while recovered.received() < LAST {
            match reply(stalled.next().await.unwrap().unwrap()) {
                Reply::Entry(entry) => {
                    assert_eq!(entry.seq, recovered.received() + 1);
                    recovered.receive(entry).unwrap();
                }
                Reply::Watermark { head, .. } => assert_eq!(head, recovered.received()),
                other => panic!("Unexpected relay response {other:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(recovered.view(), reader.snapshot().model.as_deref());
    assert_eq!(recovered.last_edit(), Some(prior));
    server.abort();
}
