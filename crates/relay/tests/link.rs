//! The registration socket is independent of the live log.
use futures_util::{SinkExt, StreamExt};
use mellow_relay::{Log, router};
use mellow_wire::{Id, link::*};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest, http},
};

async fn server(log: Log) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(log)).await.unwrap() });
    format!("ws://{address}")
}

fn auth(base: &str, path: &str, token: &str) -> http::Request<()> {
    let mut request = format!("{base}{path}").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

async fn denied(request: http::Request<()>, expected: u16) {
    let Err(Error::Http(reply)) = connect_async(request).await else {
        panic!("unexpected upgrade result")
    };
    assert_eq!(reply.status().as_u16(), expected);
}

#[tokio::test]
async fn each_role_gets_one_bounded_request() {
    let dir = tempfile::tempdir().unwrap();
    let mut log = Log::create(&dir.path().join("relay")).unwrap();
    let code = log.first_device("wss://my.example/v1/live", false).unwrap();
    let address = server(log).await;
    let checkpoint = mellow_wire::checkpoint::PATH;
    denied(auth(&address, checkpoint, code.permit()), 401).await;
    denied(
        auth(&address, &format!("{checkpoint}?query=1"), code.permit()),
        403,
    )
    .await;
    let mut from_page = auth(&address, checkpoint, code.permit());
    from_page
        .headers_mut()
        .insert("origin", "https://my.example".parse().unwrap());
    denied(from_page, 403).await;
    denied(auth(&address, "/v1/devices", code.permit()), 401).await;
    denied(auth(&address, "/v1/devices?query=1", code.permit()), 403).await;
    let mut cross = auth(&address, "/v1/devices", code.permit());
    cross
        .headers_mut()
        .insert("origin", "https://my.example".parse().unwrap());
    denied(cross, 403).await;
    denied(auth(&address, "/v1/recovery", code.permit()), 401).await;
    denied(auth(&address, "/v1/recovery?query=1", code.permit()), 403).await;
    let request = || auth(&address, "/v1/link", code.permit());
    denied(auth(&address, "/v1/live", code.permit()), 401).await;
    denied(auth(&address, "/v1/link?query=1", code.permit()), 403).await;
    let mut origin = request();
    origin
        .headers_mut()
        .insert("origin", "https://my.example".parse().unwrap());
    denied(origin, 403).await;
    let mut extra = request();
    extra
        .headers_mut()
        .append("authorization", "Bearer another".parse().unwrap());
    denied(extra, 401).await;
    let token = "A".repeat(43);
    denied(auth(&address, "/v1/link", &token), 401).await;
    let (mut socket, _) = connect_async(request()).await.unwrap();
    let id = Id::new_v4();
    let action = Action::Apply(Candidate {
        device: id,
        credential: credential_digest(&token),
        proof: String::new(),
    });
    let body = Request {
        version: VERSION,
        ticket: code.ticket(),
        action,
    };
    socket
        .send(Message::Text(serde_json::to_string(&body).unwrap().into()))
        .await
        .unwrap();
    let Some(Ok(Message::Text(data))) = socket.next().await else {
        panic!("missing reply")
    };
    assert!(serde_json::from_slice::<Reply>(data.as_bytes()).unwrap() == Reply::Approved);
    assert!(matches!(socket.next().await, Some(Ok(Message::Close(_)))));
    denied(auth(&address, "/v1/live", &token), 401).await;
    denied(auth(&address, "/v1/devices", &token), 401).await;
    let (mut bad, _) = connect_async(auth(&address, "/v1/link", &token))
        .await
        .unwrap();
    bad.send(Message::Text("x".repeat(MAX_FRAME + 1).into()))
        .await
        .unwrap();
    assert!(!matches!(bad.next().await, Some(Ok(Message::Text(_)))));
    denied(auth(&address, "/v1/live", &token), 401).await;
    let lab = server(Log::create(&dir.path().join("lab")).unwrap()).await;
    denied(auth(&lab, checkpoint, &token), 404).await;
    denied(auth(&lab, "/v1/link", &token), 404).await;
    denied(auth(&lab, "/v1/devices", &token), 404).await;
    denied(auth(&lab, "/v1/recovery", &token), 404).await;
}
