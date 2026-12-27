use super::*;

fn isolated() -> (tempfile::TempDir, Trial) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("peers");
    crate::setup(&folder, "wss://desk.example:9443/v1/live", 2).unwrap();
    let trial = Trial {
        owner: Owner {
            login: "test".into(),
            host: "desk.example:9443".into(),
            id: 7,
        },
        windows: Slot::load(&folder, 1, Platform::Windows).unwrap(),
        android: Slot::load(&folder, 2, Platform::Android).unwrap(),
        db: folder.join("relay.sqlite"),
        presence: Presence::default(),
    };
    (dir, trial)
}

#[test]
fn retry_is_bound_to_the_same_installation_and_tailnet_node() {
    let (_dir, t) = isolated();
    let id = Id::new_v4();
    let win = Peer {
        platform: Platform::Windows,
        node: "pc-a".into(),
    };
    assert_eq!(t.summary().unwrap()["windows"], "waiting");
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {}", t.windows.profile.token)
            .parse()
            .unwrap(),
    );
    assert!(!t.check(&headers, &win));
    assert!(t.windows.reserve(&win.node, id).unwrap());
    assert!(t.windows.reserve(&win.node, id).unwrap());
    assert!(t.check(&headers, &win));
    assert!(!t.windows.reserve("pc-b", id).unwrap());
    assert!(!t.windows.reserve(&win.node, Id::new_v4()).unwrap());
    assert!(!t.check(
        &headers,
        &Peer {
            platform: Platform::Windows,
            node: "pc-b".into()
        }
    ));
    let android = Peer {
        platform: Platform::Android,
        node: "fold".into(),
    };
    assert!(t.android.reserve(&android.node, Id::new_v4()).unwrap());
    assert!(!t.check(&headers, &android));
    let status = t.summary().unwrap();
    assert_eq!(status["windows"], "offline");
    assert_eq!(status["sequence"], 0);
    assert!(status["last"].is_null());
    let json = status.to_string();
    for secret in [
        &t.windows.profile.key,
        &t.windows.profile.token,
        &t.android.profile.token,
    ] {
        assert!(!json.contains(secret));
    }
}

#[test]
fn simultaneous_claims_cannot_reuse_a_device() {
    let (_dir, t) = isolated();
    let barrier = std::sync::Barrier::new(8);
    let won = std::thread::scope(|s| {
        let contenders: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    let installation = Id::new_v4();
                    barrier.wait();
                    t.android.reserve("phone", installation).unwrap()
                })
            })
            .collect();
        contenders
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|ok| *ok)
            .count()
    });
    assert_eq!(won, 1);
}
#[tokio::test]
async fn enrollment_checks_the_build_and_never_issues_a_revoked_profile() {
    use futures_util::StreamExt;
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Error, Message as ClientMessage, client::IntoClientRequest},
    };

    let (_dir, trial) = isolated();
    let t = Arc::new(trial);
    let step = Router::new()
        .route("/v1/join", get(join))
        .with_state(t.clone())
        .layer(Extension(Peer {
            node: "fold".into(),
            platform: Platform::Android,
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/v1/join", listener.local_addr().unwrap());
    let serving = tokio::spawn(async move { axum::serve(listener, step).await.unwrap() });
    let connect = |os: &str, scope: Id, local: Id| {
        let mut r = url.as_str().into_client_request().unwrap();
        let h = r.headers_mut();
        h.insert("x-mellow-test", scope.to_string().parse().unwrap());
        h.insert("x-mellow-platform", os.parse().unwrap());
        h.insert("x-mellow-installation", local.to_string().parse().unwrap());
        connect_async(r)
    };
    let id = Id::new_v4();
    let binding = t.android.profile.binding;
    let scope = binding.stream.scope;
    for (platform, target, local) in [
        ("windows", scope, id),
        ("android", Id::new_v4(), id),
        ("android", scope, Id::nil()),
    ] {
        assert!(
            matches!(connect(platform,target,local).await, Err(Error::Http(r)) if r.status()==DENIED)
        );
    }
    assert!(!t.android.claim.exists());
    for _ in 0..2 {
        let (mut client, _) = connect("android", scope, id).await.unwrap();
        let Some(Ok(ClientMessage::Binary(bytes))) = client.next().await else {
            panic!()
        };
        let issued: Profile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(binding, issued.binding);
        assert!(issued.token == t.android.profile.token && issued.key == t.android.profile.key);
    }
    assert!(
        matches!(connect("android",scope,Id::new_v4()).await, Err(Error::Http(r)) if r.status()==DENIED)
    );
    Log::open(&t.db).unwrap().revoke(binding.device).unwrap();
    assert!(matches!(connect("android",scope,id).await, Err(Error::Http(r)) if r.status()==DENIED));
    serving.abort();
}
