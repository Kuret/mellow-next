//! Admission tests for the standalone TLS listener. The setup code may open
//! only the link route and must never be accepted as an HTTP header.
use mellow_relay::{Log, router, serve_direct};
use mellow_wire::{
    direct::Identity,
    link::{Authentication, Transport},
};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_tungstenite::{
    Connector, connect_async, connect_async_tls_with_config,
    tungstenite::{Error, client::IntoClientRequest, http::header},
};

async fn upgrade(
    host: &str,
    route: &str,
    auth: Authentication<'_>,
    extra: Option<(header::HeaderName, &str)>,
) -> u16 {
    let Authentication::Key { identity, pin } = auth else {
        panic!()
    };
    let mut request = format!("wss://{host}{route}")
        .into_client_request()
        .unwrap();
    if let Some((header, value)) = extra {
        request.headers_mut().insert(header, value.parse().unwrap());
    }
    let tls = Connector::Rustls(Arc::new(identity.client(pin).unwrap()));
    match connect_async_tls_with_config(request, None, true, Some(tls)).await {
        Ok((_, response)) => response.status().as_u16(),
        Err(Error::Http(response)) => response.status().as_u16(),
        _ => panic!("Expected an authenticated TLS channel"),
    }
}

#[tokio::test]
async fn the_tls_proof_is_required_but_does_not_grant_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("relay.sqlite");
    let mut log = Log::create(&path).unwrap();
    let identity = Identity::from_seed(&[4; 32]).unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = socket.local_addr().unwrap().to_string();
    let endpoint = Transport::direct_endpoint(&host, identity.fingerprint()).unwrap();
    let code = log.first_device(&endpoint, false).unwrap();
    let mode = code.transport();
    let direct = tokio::spawn(serve_direct(socket, log, identity));

    let setup = || mode.authenticate(code.permit()).unwrap();
    let unknown = mode.issue();
    for path in [
        "/v1/link",
        "/v1/live",
        "/v1/devices",
        "/v1/recovery",
        mellow_wire::checkpoint::PATH,
    ] {
        assert_eq!(
            upgrade(&host, path, mode.authenticate(&unknown).unwrap(), None).await,
            401
        );
        let expected = if path == "/v1/link" { 101 } else { 401 };
        assert_eq!(upgrade(&host, path, setup(), None).await, expected);
    }
    assert_eq!(
        upgrade(
            &host,
            "/v1/link",
            setup(),
            Some((header::AUTHORIZATION, "Bearer untrusted"))
        )
        .await,
        401
    );
    assert_eq!(
        upgrade(
            &host,
            "/v1/link",
            setup(),
            Some((header::ORIGIN, "https://browser.test"))
        )
        .await,
        403
    );
    assert_eq!(upgrade(&host, "/v1/link?a=b", setup(), None).await, 403);
    for route in ["/v1/join", "/", "/status", "/personal"] {
        assert_eq!(upgrade(&host, route, setup(), None).await, 404);
    }
    assert!(connect_async(format!("ws://{host}/v1/link")).await.is_err());
    assert_eq!(upgrade(&host, "/v1/link", setup(), None).await, 101);
    direct.abort();

    // Accidentally mounting this database on an ordinary proxy must fail closed.
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let plain = format!("ws://{}/v1/link", socket.local_addr().unwrap());
    let router = router(Log::open(&path).unwrap());
    let proxy = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let mut request = plain.into_client_request().unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", Transport::Proxy.issue().as_str())
            .parse()
            .unwrap(),
    );
    assert!(matches!(connect_async(request).await,Err(Error::Http(r)) if r.status()==401));
    proxy.abort();
}

#[tokio::test]
async fn refuses_a_different_identity_before_listening() {
    for address in [
        "wss://relay.test/v1/live".to_string(),
        Transport::direct_endpoint("relay.test", [1; 32]).unwrap(),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut log = Log::create(&dir.path().join("relay.sqlite")).unwrap();
        log.first_device(&address, false).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let wrong = Identity::from_seed(&[2; 32]).unwrap();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            serve_direct(listener, log, wrong),
        )
        .await;
        assert!(result.unwrap().is_err());
    }
}
#[tokio::test]
async fn a_different_pinned_server_stops_automatic_retries() {
    use mellow_sync::{Binding, Client, Connection, Key, Profile};
    use mellow_wire::{Id, Stop, Stream};

    let dir = tempfile::tempdir().unwrap();
    let mut log = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let replacement = Identity::from_seed(&[4; 32]).unwrap();
    log.first_device(
        &Transport::direct_endpoint(&host, replacement.fingerprint()).unwrap(),
        false,
    )
    .unwrap();
    let serving = tokio::spawn(serve_direct(listener, log, replacement));

    let expected = Identity::from_seed(&[2; 32]).unwrap();
    let endpoint = Transport::direct_endpoint(&host, expected.fingerprint()).unwrap();
    let profile = Profile {
        token: Transport::parse(&endpoint).unwrap().issue().to_string(),
        endpoint,
        key: Key::generate().encode(),
        binding: Binding {
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
            device: Id::new_v4(),
        },
    };
    let client = Client::start(&dir.path().join("device.sqlite"), profile).unwrap();
    let mut updates = client.subscribe();
    let state = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        updates.wait_for(|s| !matches!(s.connection, Connection::Connecting)),
    )
    .await
    .unwrap()
    .unwrap()
    .connection;
    assert_eq!(
        state,
        Connection::Paused(Stop::WrongStream),
        "{:?}",
        client.health()
    );
    serving.abort();
}
#[tokio::test]
async fn retiring_a_key_drains_connections_before_the_next_listener_starts() {
    use futures_util::StreamExt;
    use mellow_relay::serve_direct_until;
    use mellow_wire::{
        Id,
        link::{Action, Candidate, Reply, Request, VERSION},
    };
    use tokio::{
        io::AsyncReadExt,
        net::TcpStream,
        sync::oneshot,
        time::{Duration, timeout},
    };
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("relay.sqlite");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let identity = Identity::from_seed(&[21; 32]).unwrap();
    let mut db = Log::create(&path).unwrap();
    let address = Transport::direct_endpoint(&host, identity.fingerprint()).unwrap();
    let code = db.first_device(&address, false).unwrap();
    let ticket = code.ticket();
    let mode = code.transport();
    let secret = mode.issue();
    let device = Id::new_v4();
    let credential = mode.credential(&secret).unwrap();
    let request = |action| Request {
        version: VERSION,
        ticket,
        action,
    };
    assert!(
        db.register(
            ticket.permit,
            request(Action::Apply(Candidate {
                device,
                credential,
                proof: String::new()
            }))
        )
        .unwrap()
            == Reply::Approved
    );
    assert!(
        db.register(credential, request(Action::Activate(device)))
            .unwrap()
            == Reply::Active(device)
    );
    let (finish, drain) = oneshot::channel();
    let runner = tokio::spawn(async move {
        serve_direct_until(&listener, db, identity, async {
            drain.await.unwrap();
            Ok(())
        })
        .await
        .unwrap();
        listener
    });
    let mut pending = TcpStream::connect(&host).await.unwrap();
    let Authentication::Key { identity, pin } = mode.authenticate(&secret).unwrap() else {
        panic!()
    };
    let tls = Connector::Rustls(Arc::new(identity.client(pin).unwrap()));
    let mut connections = Vec::new();
    for route in [
        "/v1/live",
        "/v1/link",
        "/v1/devices",
        mellow_wire::checkpoint::PATH,
    ] {
        let (channel, _) = connect_async_tls_with_config(
            format!("wss://{host}{route}"),
            None,
            true,
            Some(tls.clone()),
        )
        .await
        .unwrap();
        connections.push(channel);
    }
    finish.send(()).unwrap();
    let limit = Duration::from_secs(2);
    let listener = timeout(limit, runner).await.unwrap().unwrap();
    assert!(matches!(
        timeout(limit, pending.read(&mut [0])).await.unwrap(),
        Ok(0) | Err(_)
    ));
    for mut channel in connections {
        assert!(matches!(
            timeout(limit, channel.next()).await.unwrap(),
            None | Some(Err(_))
        ));
    }
    let second = Identity::from_seed(&[21; 32]).unwrap();
    let server = tokio::spawn(serve_direct(listener, Log::open(&path).unwrap(), second));
    assert_eq!(
        upgrade(&host, "/v1/live", mode.authenticate(&secret).unwrap(), None).await,
        101
    );
    server.abort();
}
