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
#[tokio::test]
async fn the_preview_only_serves_its_public_files_to_the_tailnet_owner() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    let (dir, trial) = isolated();
    let db = Log::open(&trial.db).unwrap();
    let files = dir.path().join("files");
    fs::create_dir(&files).unwrap();
    for file in [
        "Mellow-Next.apk",
        "Mellow-Next-Windows.zip",
        "SHA256SUMS",
        "Mellow-Next.exe",
        "private",
    ] {
        fs::write(files.join(file), "contents").unwrap();
    }
    let app = routes(Arc::new(trial), db, &files).unwrap();
    let request = |path: &'static str, login: &'static str| {
        let request = Request::builder()
            .uri(path)
            .header("tailscale-user-login", login)
            .header("x-forwarded-host", "desk.example:9443")
            .header("x-forwarded-proto", "https")
            .header("x-forwarded-for", "100.64.0.1")
            .body(Body::empty())
            .unwrap();
        app.clone().oneshot(request)
    };
    for path in [
        "/",
        "/lake",
        "/ridge",
        "/autofill",
        "/field-check",
        "/field.js",
        "/storage-check/worker.js",
        "/compare",
        "/compare.js",
        "/compare.css",
        "/mark.svg",
        "/mark.png",
        "/zen-sessions.jsonlz4",
        "/sessionstore.jsonlz4",
        "/trail-note.txt",
        "/stillwater.jpg",
        "/Mellow-Next-Windows.zip",
        "/Mellow-Next.apk",
        "/SHA256SUMS",
        "/status",
    ] {
        assert_eq!(request(path, "other").await.unwrap().status(), DENIED);
        let response = request(path, "test").await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert_eq!(
            response.headers().contains_key(header::CONTENT_DISPOSITION),
            path.starts_with("/Mellow-Next")
                || matches!(
                    path,
                    "/zen-sessions.jsonlz4" | "/sessionstore.jsonlz4" | "/trail-note.txt"
                )
        );
        assert!(
            response.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("form-action 'none'")
        );
        if path == "/" {
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let html = std::str::from_utf8(&bytes).unwrap();
            assert!(html.contains("Sync → Check sync timing → Start 2-minute check"));
        } else if path == "/zen-sessions.jsonlz4" {
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            assert!(bytes.starts_with(b"mozLz40\0"));
            let home = mellow_model::Model::default();
            let isolated =
                |secure| mellow_zen::isolated(bytes.to_vec(), Id::new_v4(), &home, secure).unwrap();
            let choices = isolated(false);
            assert_eq!(choices.len(), 1);
            assert_eq!(choices[0].container, Some(4));
            assert_eq!(choices[0].plan.summary().tabs, 1);
            let choices = isolated(true);
            assert_eq!(choices.len(), 2);
            assert_eq!(choices[1].locked_space, Some((1, "Field itinerary".into())));
            assert_eq!(choices[1].plan.summary().tabs, 1);
            let session = request("/sessionstore.jsonlz4", "test").await.unwrap();
            let extra = to_bytes(session.into_body(), 65536).await.unwrap();
            assert!(extra.starts_with(b"mozLz40\0"));
            let combined = mellow_zen::prepare(
                mellow_zen::Files::pair(bytes.to_vec(), extra.into()),
                Id::new_v4(),
                &home,
            )
            .unwrap();
            let s = combined.summary();
            assert_eq!((s.folders, s.essentials, s.tabs, s.splits), (2, 1, 3, 1));
            assert_eq!(
                s.open_tabs,
                Some(mellow_zen::OpenTabs {
                    collected_ms: Some(1_798_329_600_000),
                    tabs: 1
                })
            );
            let plan = mellow_zen::prepare(bytes.to_vec(), Id::new_v4(), &home).unwrap();
            let s = plan.summary();
            assert_eq!((s.protected_spaces, s.protected_tabs), (1, 2));
            assert_eq!(
                (s.spaces, s.folders, s.essentials, s.tabs, s.splits),
                (1, 2, 1, 2, 1)
            );
            assert_eq!(
                plan.differences()[0].current_url,
                "https://desk.example:9443/lake?west"
            );
            assert_eq!(
                plan.differences()[0].pinned_url,
                "https://desk.example:9443/ridge"
            );
        } else if path == "/trail-note.txt" {
            let bytes = to_bytes(response.into_body(), 128).await.unwrap();
            assert!(bytes.starts_with(b"Stillwater Lake\n"));
        } else if path == "/field-check" {
            let policy = response.headers()["content-security-policy"]
                .to_str()
                .unwrap();
            assert!(policy.contains("script-src 'self'") && policy.contains("connect-src 'none'"));
            assert!(
                policy.contains("media-src blob:") && policy.contains("frame-ancestors 'none'")
            );
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let html = std::str::from_utf8(&bytes).unwrap();
            assert!(html.contains("src=\"/field.js\"") && html.contains("<video muted controls"));
            assert!(html.contains("<audio id=\"low\" controls"));
            assert!(html.contains("<audio id=\"high\" controls"));
            assert!(!html.contains("autoplay"));
            assert!(!html.contains("<input") && !html.contains("<form"));
        } else if path == "/field.js" {
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let js = std::str::from_utf8(&bytes).unwrap();
            assert!(js.contains("Secure; SameSite=Strict; Path=/field-check"));
            assert!(js.contains("localStorage.removeItem(") && js.contains("captureStream("));
            assert!(js.contains("indexedDB.open(") && js.contains("caches.match("));
            assert!(js.contains("navigator.serviceWorker"));
        } else if path == "/storage-check/worker.js" {
            let headers = response.headers();
            assert!(
                headers["content-security-policy"]
                    .to_str()
                    .unwrap()
                    .starts_with("default-src 'none'")
            );
            assert!(!headers.contains_key("service-worker-allowed"));
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            let js = std::str::from_utf8(&bytes).unwrap();
            assert!(!js.contains("fetch"));
        } else if path == "/compare" {
            let policy = response.headers()["content-security-policy"]
                .to_str()
                .unwrap();
            assert!(
                policy.contains("script-src 'self'")
                    && policy.contains("connect-src 'none'")
                    && policy.contains("form-action 'none'")
                    && policy.contains("frame-ancestors 'none'")
            );
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let html = std::str::from_utf8(&bytes).unwrap();
            for tag in [
                r#"src="/compare.js""#,
                r#"href="/compare.css""#,
                r#"id="trail""#,
                r#"id="trail-granite-falls""#,
                r#"id="detour""#,
                r#"id="viewport""#,
                r#"type="range""#,
            ] {
                assert!(html.contains(tag));
            }
            assert!(!html.contains("<form"));
        } else if path == "/compare.js" {
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let script = std::str::from_utf8(&bytes).unwrap();
            assert!(script.contains("Take the ferry") && script.contains("Cross the bridge"));
            for external in [
                "fetch(",
                "sendBeacon",
                "XMLHttpRequest",
                "localStorage",
                "cookie",
                "WebSocket",
            ] {
                assert!(!script.contains(external));
            }
        } else if path == "/autofill" {
            let policy = response.headers()["content-security-policy"]
                .to_str()
                .unwrap();
            for rule in [
                "script-src 'none'",
                "connect-src 'none'",
                "form-action 'none'",
                "frame-ancestors 'none'",
            ] {
                assert!(policy.contains(rule));
            }
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let html = std::str::from_utf8(&bytes).unwrap();
            assert!(!html.contains("<script"));
            assert!(html.contains("Start sign-in mode"));
            assert!(html.contains("Allow Autofill for this page"));
            let form = html.split_once("<form ").unwrap().1;
            assert!(form.contains("autocomplete=\"username\""));
            assert!(form.contains("type=\"password\" autocomplete=\"current-password\""));
            assert!(form.contains("type=\"reset\""));
            for attribute in [" name=", " action=", " value=", "type=\"submit\""] {
                assert!(!form.contains(attribute));
            }
        } else if matches!(path, "/lake" | "/ridge") {
            let policy = response.headers()["content-security-policy"]
                .to_str()
                .unwrap();
            assert!(policy.contains("script-src 'none'") && policy.contains("connect-src 'none'"));
            let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
            let html = std::str::from_utf8(&bytes).unwrap();
            assert!(html.contains("<textarea") && !html.contains("<script") && !html.contains('{'));
            assert!(html.contains("<input type=\"file\"") && !html.contains("<form"));
            assert!(html.contains("href=\"/trail-note.txt\""));
            assert!(html.contains(if path == "/lake" {
                "href=\"/ridge\""
            } else {
                "href=\"/lake\""
            }));
        }
    }
    for path in [
        "/Mellow-Next.exe",
        "/private",
        "/peers/peer-1.mellow.json",
        "/personal",
        "/personal/Mellow-Next-Personal.apk",
    ] {
        assert_eq!(
            request(path, "test").await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }
}
#[tokio::test]
async fn standalone_downloads_are_optional_private_and_explicit() -> Result<()> {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use std::os::unix::fs::{DirBuilderExt, symlink};
    use tower::ServiceExt;
    let (dir, trial) = isolated();
    let files = dir.path().join("files");
    fs::create_dir(&files)?;
    for item in ["Mellow-Next.apk", "Mellow-Next-Windows.zip", "SHA256SUMS"] {
        fs::write(files.join(item), "paired")?;
    }
    let personal = files.join("personal");
    let trial = Arc::new(trial);
    let load = || routes(trial.clone(), Log::open(&trial.db)?, &files);
    let request = |path: &str, owner: bool| {
        Request::builder()
            .uri(path)
            .header("tailscale-user-login", if owner { "test" } else { "other" })
            .header("x-forwarded-host", "desk.example:9443")
            .header("x-forwarded-proto", "https")
            .header("x-forwarded-for", "100.64.0.1")
            .body(Body::empty())
            .unwrap()
    };
    let before = load()?.oneshot(request("/", true)).await?;
    let html = to_bytes(before.into_body(), 65536).await?;
    assert!(!std::str::from_utf8(&html)?.contains("/personal"));
    symlink(&files, &personal)?;
    assert!(load().is_err());
    fs::remove_file(&personal)?;
    fs::DirBuilder::new().mode(0o700).create(&personal)?;
    let link = personal.join("SHA256SUMS");
    assert!(load().is_err());
    for (name, _) in REGULAR {
        fs::write(personal.join(name), "regular builds")?;
    }
    fs::remove_file(&link)?;
    symlink(files.join("SHA256SUMS"), &link)?;
    assert!(load().is_err());
    fs::remove_file(&link)?;
    fs::write(&link, "checksums")?;
    fs::write(personal.join("setup-code.txt"), "not available")?;
    let previous = load()?;
    let page = previous.clone().oneshot(request("/personal", true)).await?;
    let html = to_bytes(page.into_body(), 65536).await?;
    assert!(!std::str::from_utf8(&html)?.contains("/personal/apple"));
    assert!(!std::str::from_utf8(&html)?.contains("/personal/server"));
    assert_eq!(
        previous
            .clone()
            .oneshot(request("/personal/server/", true))
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    assert!(!std::str::from_utf8(&html)?.contains(CHECKS.0));
    for (name, _) in APPLE.into_iter().chain(CONNECTORS).chain([CHECKS]) {
        let path = format!("/personal/{name}");
        assert_eq!(
            previous
                .clone()
                .oneshot(request(&path, true))
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    let checks = personal.join(CHECKS.0);
    symlink(&link, &checks)?;
    assert!(load().is_err());
    fs::remove_file(&checks)?;
    fs::write(&checks, "")?;
    assert!(load().is_err());
    fs::write(&checks, "regular checks")?;
    let check_only = load()?.oneshot(request("/personal", true)).await?;
    let html = to_bytes(check_only.into_body(), 65536).await?;
    assert!(std::str::from_utf8(&html)?.contains(CHECKS.0));
    fs::write(personal.join(APPLE[0].0), "regular project")?;
    assert!(load().is_err());
    let source = personal.join(APPLE[1].0);
    symlink(&link, &source)?;
    assert!(load().is_err());
    fs::remove_file(&source)?;
    fs::write(&source, "regular source")?;
    let before = load()?.oneshot(request("/personal", true)).await?;
    let html = to_bytes(before.into_body(), 65536).await?;
    assert!(!std::str::from_utf8(&html)?.contains("/personal/1password"));
    fs::write(personal.join(CONNECTORS[0].0), "regular zip")?;
    assert!(load().is_err());
    let connector = personal.join(CONNECTORS[1].0);
    symlink(&link, &connector)?;
    assert!(load().is_err());
    fs::remove_file(&connector)?;
    fs::write(&connector, "regular tar")?;
    let server = files.join("server");
    fs::DirBuilder::new().mode(0o700).create(&server)?;
    assert!(load().is_err());
    for (name, _) in SERVER {
        fs::write(server.join(name), "server release")?;
    }
    fs::write(server.join("relay.key"), "not available")?;
    let script = server.join("install.sh");
    fs::remove_file(&script)?;
    symlink(&link, &script)?;
    assert!(load().is_err());
    fs::remove_file(&script)?;
    fs::write(&script, "server release")?;
    let sums = server.join("SHA256SUMS");
    let known = "334cb4b6ffd3fc9da6ea7fd6ceb309e8243a21af9263c8440e2677b19bb9e494  install.sh\n";
    fs::write(&sums, known)?;
    let app = load()?;
    let page = app.clone().oneshot(request("/personal", true)).await?;
    let html = to_bytes(page.into_body(), 65536).await?;
    let personal_page = std::str::from_utf8(&html)?;
    assert!(personal_page.contains("Ctrl+E"));
    assert!(personal_page.contains("Chromium and Gecko use the same filter lists"));
    assert!(personal_page.contains(">Ladybird<"));
    assert!(!personal_page.contains("Try-Ladybird.cmd"));
    assert!(personal_page.contains("/personal/apple"));
    assert!(personal_page.contains("/personal/server/"));
    let page = app
        .clone()
        .oneshot(request("/personal/server/", true))
        .await?;
    let html = to_bytes(page.into_body(), 65536).await?;
    let server_page = std::str::from_utf8(&html)?;
    assert!(server_page.contains("https://desk.example:9443/personal/server/install.sh 334cb4b6ffd3fc9da6ea7fd6ceb309e8243a21af9263c8440e2677b19bb9e494"));
    assert!(server_page.contains("sha256sum &lt;"));
    assert!(server_page.contains("&gt;&amp;2"));
    assert!(!server_page.contains("@INSTALL@"));
    assert!(!server_page.contains("| sh"));
    assert!(relay_command("site.example;echo", &server).is_err());
    assert!(relay_command("site.example/other", &server).is_err());
    assert!(!server_page.contains("wss://"));
    for (name, mime) in SERVER {
        let path = format!("/personal/server/{name}");
        assert!(server_page.contains(&path));
        assert_eq!(
            app.clone().oneshot(request(&path, false)).await?.status(),
            DENIED
        );
        let mut get = request(&path, true);
        get.headers_mut()
            .insert(header::RANGE, "bytes=0-5".parse()?);
        let response = app.clone().oneshot(get).await?;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
        assert_eq!(
            response.headers().contains_key(header::CONTENT_DISPOSITION),
            name.ends_with(".gz")
        );
        assert_eq!(
            to_bytes(response.into_body(), 128).await?.as_ref(),
            if name == "SHA256SUMS" {
                &known.as_bytes()[..6]
            } else {
                b"server"
            }
        );
    }
    fs::write(&script, "new release")?;
    let page = || app.clone().oneshot(request("/personal/server", true));
    assert_eq!(page().await?.status(), UNAVAILABLE);
    let new_digest = "c75af4a2cbca7268009788dec49cd13e87f252e9304f834638baf9a3f67cde5e";
    let new_sum = format!("{new_digest}  install.sh\n");
    fs::write(&sums, new_sum.repeat(2))?;
    assert_eq!(page().await?.status(), UNAVAILABLE);
    fs::write(&sums, new_sum)?;
    let changed = to_bytes(page().await?.into_body(), 65536).await?;
    assert!(std::str::from_utf8(&changed)?.contains(new_digest));
    for page in [
        "/personal",
        "/personal/",
        "/personal/setup",
        "/personal/guide",
        "/personal/apple",
        "/personal/1password",
        "/personal/server",
        "/personal/server/",
    ] {
        assert_eq!(
            app.clone().oneshot(request(page, false)).await?.status(),
            DENIED
        );
        let response = app.clone().oneshot(request(page, true)).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let h = response.headers();
        assert_eq!(h[header::CACHE_CONTROL], "private, no-store");
        assert!(
            h["content-security-policy"]
                .to_str()?
                .contains("script-src 'none'")
        );
    }
    for (name, mime) in REGULAR
        .into_iter()
        .chain(APPLE)
        .chain(CONNECTORS)
        .chain([CHECKS])
    {
        let path = format!("/personal/{name}");
        assert!(personal_page.contains(&path));
        assert_eq!(
            app.clone().oneshot(request(&path, false)).await?.status(),
            DENIED
        );
        let mut get = request(&path, true);
        get.headers_mut()
            .insert(header::RANGE, "bytes=0-6".parse()?);
        let response = app.clone().oneshot(get).await?;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
        let attachment = name != "SHA256SUMS";
        assert_eq!(
            response.headers().contains_key(header::CONTENT_DISPOSITION),
            attachment
        );
        let body = to_bytes(response.into_body(), 128).await?;
        assert_eq!(
            body.as_ref(),
            if attachment { b"regular" } else { b"checksu" }
        );
    }
    for private in [
        "/personal/setup-code.txt",
        "/personal/relay.sqlite",
        "/personal/server/relay.key",
        "/personal/server/setup-code.txt",
        "/personal/server/%2e%2e/peers/relay.sqlite",
        "/personal/%2e%2e/peers/peer-1.mellow.json",
        "/personal/Mellow-Next.apk",
    ] {
        assert_eq!(
            app.clone().oneshot(request(private, true)).await?.status(),
            StatusCode::NOT_FOUND
        );
    }
    for route in [
        "/v1/link",
        "/v1/recovery",
        "/v1/devices",
        mellow_wire::checkpoint::PATH,
    ] {
        assert_eq!(
            app.clone().oneshot(request(route, true)).await?.status(),
            DENIED
        );
    }
    Ok(())
}
