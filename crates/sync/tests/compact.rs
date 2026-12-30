use futures_util::{SinkExt, StreamExt};
use mellow_model::Id;
use mellow_relay::{Log, router};
use mellow_wire::{Entry, Envelope, Header, Reply, Request, Stop, Stream, VERSION, compact};
use std::time::Duration;
use tokio::{
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<TcpStream>;

async fn follow(
    address: std::net::SocketAddr,
    stream: Stream,
    token: &str,
    compact: Option<u16>,
) -> Socket {
    let mut request = format!("ws://{address}/v1/live")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut socket, _) = client_async(request, TcpStream::connect(address).await.unwrap())
        .await
        .unwrap();
    let hello = Request::Follow {
        version: VERSION,
        stream,
        cursor: 0,
        positions: vec![],
        compact,
    };
    send_json(&mut socket, hello).await;
    socket
}

async fn send_json(socket: &mut Socket, request: Request) {
    socket
        .send(Message::Text(
            serde_json::to_string(&request).unwrap().into(),
        ))
        .await
        .unwrap();
}

async fn next(socket: &mut Socket, binary: bool) -> Reply {
    let frame = timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    match frame {
        Message::Text(body) if !binary => serde_json::from_str(&body).unwrap(),
        Message::Binary(bytes) if binary => compact::response(&bytes).unwrap(),
        _ => panic!("unexpected frame"),
    }
}

async fn head(socket: &mut Socket, expected: u64, format: Option<u16>) {
    let Reply::Watermark { head, compact, .. } = next(socket, false).await else {
        panic!()
    };
    assert_eq!((head, compact), (expected, format));
}

// The same account can have old phones, new desktops and a peer offering
// an unknown version. Their wire choices must not change the stored log.
#[tokio::test]
async fn per_connection_format_preserves_live_replay_and_duplicate_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("relay.sqlite");
    let mut log = Log::create(&path).unwrap();
    let stream = log.add_stream().unwrap();
    let (writer, a) = log.enroll(stream).unwrap();
    let (older, b) = log.enroll(stream).unwrap();
    let (_, c) = log.enroll(stream).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router(log)).await.unwrap() });
    let binary = Some(compact::VERSION);
    let mut modern = follow(address, stream, &a, binary).await;
    let mut legacy = follow(address, stream, &b, None).await;
    let mut future = follow(address, stream, &c, Some(99)).await;
    head(&mut modern, 0, binary).await;
    head(&mut legacy, 0, None).await;
    head(&mut future, 0, None).await;

    let first = Envelope {
        header: Header {
            version: VERSION,
            stream,
            author: writer,
            counter: 1,
            op: Id::new_v4(),
        },
        sealed: "x".repeat(60),
    };
    let bytes = compact::push(&first).unwrap();
    modern
        .send(Message::Binary(bytes.clone().into()))
        .await
        .unwrap();
    let receipt = Reply::Receipt {
        op: first.header.op,
        seq: 1,
    };
    let entry = Reply::Entry(Entry {
        seq: 1,
        envelope: first.clone(),
    });
    assert_eq!(next(&mut modern, true).await, receipt);
    assert_eq!(next(&mut modern, true).await, entry);
    assert_eq!(next(&mut legacy, false).await, entry);
    assert_eq!(next(&mut future, false).await, entry);
    send_json(&mut modern, Request::Push(first.clone())).await;
    assert_eq!(next(&mut modern, true).await, receipt);
    send_json(&mut modern, Request::Ping).await;
    head(&mut modern, 1, binary).await;

    let mut second = first;
    second.header.author = older;
    second.header.op = Id::new_v4();
    send_json(&mut legacy, Request::Push(second.clone())).await;
    assert_eq!(
        next(&mut legacy, false).await,
        Reply::Receipt {
            op: second.header.op,
            seq: 2
        }
    );
    let second_entry = Reply::Entry(Entry {
        seq: 2,
        envelope: second,
    });
    assert_eq!(next(&mut modern, true).await, second_entry);
    assert_eq!(next(&mut legacy, false).await, second_entry);
    assert_eq!(next(&mut future, false).await, second_entry);
    future
        .send(Message::Binary(bytes.clone().into()))
        .await
        .unwrap();
    assert_eq!(
        next(&mut future, false).await,
        Reply::Stop(Stop::Unsupported)
    );

    let mut replay = follow(address, stream, &c, binary).await;
    assert_eq!(next(&mut replay, true).await, entry);
    assert_eq!(next(&mut replay, true).await, second_entry);
    head(&mut replay, 2, binary).await;
    replay
        .send(Message::Binary(bytes[..bytes.len() - 1].to_vec().into()))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut replay, false).await,
        Reply::Stop(Stop::Invalid)
    ));
    assert_eq!(
        Log::open(&path).unwrap().follow(writer, stream, 0).unwrap(),
        Ok(2)
    );
    server.abort();
}
