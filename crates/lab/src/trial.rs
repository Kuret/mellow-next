//! One Windows and one Android client behind a private Tailscale Serve socket.
//! No changes to the ordinary relay's API or trust requirements.
mod access;
#[cfg(test)]
mod tests;
use access::{Owner, Peer, Platform, one};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Json, Router,
    extract::{
        Request, State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use mellow_relay::{Log, Presence, credential_digest};
use mellow_sync::{Profile, validate_endpoint};
use mellow_wire::Id;
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::net::UnixListener;
use tower_http::services::ServeFile;

const DENIED: StatusCode = StatusCode::FORBIDDEN;
const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
type HttpResult<T> = Result<T, StatusCode>;

struct Slot {
    profile: Profile,
    claim: PathBuf,
}

impl Slot {
    fn load(dir: &Path, index: usize, platform: Platform) -> Result<Self> {
        let path = dir.join(format!("peer-{index}.mellow.json"));
        let profile: Profile = serde_json::from_slice(&fs::read(path)?)?;
        validate_endpoint(&profile.endpoint)?;
        Ok(Self {
            profile,
            claim: dir.join(format!("{}.claim", platform.name())),
        })
    }

    fn accepts(&self, node: &str, installation: Option<Id>) -> bool {
        let read = || -> Option<_> {
            let pair: (String, Id) = serde_json::from_slice(&fs::read(&self.claim).ok()?).ok()?;
            Some(pair.0 == node && installation.is_none_or(|id| id == pair.1))
        };
        read().unwrap_or(false)
    }

    // An interrupted download can retry on the same local installation. A
    // different PC, a second phone or a fresh database cannot reuse its counter.
    fn reserve(&self, node: &str, installation: Id) -> Result<bool> {
        let mut file = tempfile::NamedTempFile::new_in(self.claim.parent().unwrap())?;
        file.write_all(&serde_json::to_vec(&(node, installation))?)?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(&self.claim) {
            Ok(_) => Ok(true),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                Ok(self.accepts(node, Some(installation)))
            }
            Err(error) => Err(error.error.into()),
        }
    }

    fn state(&self, presence: &Presence) -> &'static str {
        if presence.connected(self.profile.binding.device) {
            "live"
        } else if self.claim.exists() {
            "offline"
        } else {
            "waiting"
        }
    }
}

struct Trial {
    owner: Owner,
    windows: Slot,
    android: Slot,
    db: PathBuf,
    presence: Presence,
}

impl Trial {
    fn slot(&self, p: Platform) -> &Slot {
        match p {
            Platform::Windows => &self.windows,
            Platform::Android => &self.android,
        }
    }
    fn check(&self, headers: &HeaderMap, peer: &Peer) -> bool {
        let slot = self.slot(peer.platform);
        let token = one(headers, "authorization").and_then(|s| s.strip_prefix("Bearer "));
        slot.accepts(&peer.node, None)
            && token.is_some_and(|s| credential_digest(s) == credential_digest(&slot.profile.token))
    }

    fn summary(&self) -> Result<Value> {
        let db = Log::open(&self.db)?;
        let b = self.windows.profile.binding;
        let head = db
            .follow(b.device, b.stream, 0)?
            .ok()
            .context("Test stream unavailable.")?;
        let last = if head > 0 {
            let page = db
                .read(b.device, b.stream, head - 1, head)?
                .ok()
                .context("Missing edit.")?;
            let edit = page.first().context("Missing edit.")?.envelope.header;
            Some(json!({
                "code":edit.op.simple().to_string()[..6].to_uppercase(),
                "from":if edit.author==b.device {"Windows"} else {"Android"},
            }))
        } else {
            None
        };
        Ok(json!({
            "windows":self.windows.state(&self.presence),
            "android":self.android.state(&self.presence),
            "sequence":head,
            "last":last,
        }))
    }
}

async fn access(
    State(trial): State<Arc<Trial>>,
    mut req: Request,
    next: Next,
) -> HttpResult<Response> {
    let headers = req.headers();
    let ip = trial.owner.authorize(headers).ok_or(DENIED)?;
    // The test profiles cannot be used for personal setup or management.
    if req.uri().path().starts_with("/v1/") {
        if !matches!(req.uri().path(), "/v1/join" | "/v1/live") {
            return Err(DENIED);
        }
        if headers.contains_key(header::ORIGIN) {
            return Err(DENIED);
        }
        let state = access::status().await.map_err(|_| UNAVAILABLE)?;
        let peer = trial.owner.peer(&state, ip).ok_or(DENIED)?;
        if req.uri().path() == "/v1/live" && !trial.check(headers, &peer) {
            return Err(DENIED);
        }
        req.extensions_mut().insert(peer);
    }
    let path = req.uri().path();
    let download = path.starts_with("/Mellow-Next")
        || path.starts_with("/personal/Mellow-Next")
        || path.starts_with("/personal/server/Mellow-Next")
        || matches!(
            path,
            "/zen-sessions.jsonlz4" | "/sessionstore.jsonlz4" | "/trail-note.txt"
        );
    let static_page = matches!(path, "/lake" | "/ridge" | "/autofill" | "/personal")
        || path.starts_with("/personal/");
    let storage_worker = path == "/storage-check/worker.js";
    let field_check = matches!(path, "/field-check" | "/compare");
    let mut response = next.run(req).await;
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    // Practice inputs never submit. The picker and native Autofill can be
    // exercised without letting a page script or form send anything back.
    let policy = if field_check {
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; media-src blob:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    } else if storage_worker {
        "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    } else if static_page {
        "default-src 'none'; script-src 'none'; style-src 'self'; img-src 'self'; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    } else {
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    };
    h.insert("content-security-policy", policy.parse().unwrap());
    if download {
        h.insert(header::CONTENT_DISPOSITION, "attachment".parse().unwrap());
    }
    Ok(response)
}

async fn join(
    State(trial): State<Arc<Trial>>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> HttpResult<Response> {
    let id = |name| {
        one(&headers, name)
            .and_then(|s| s.parse::<Id>().ok())
            .filter(|id| !id.is_nil())
            .ok_or(DENIED)
    };
    let installation = id("x-mellow-installation")?;
    let slot = trial.slot(peer.platform);
    if one(&headers, "x-mellow-platform") != Some(peer.platform.name())
        || id("x-mellow-test")? != slot.profile.binding.stream.scope
    {
        return Err(DENIED);
    }
    let bytes = tokio::task::spawn_blocking(move || {
        let slot = trial.slot(peer.platform);
        let db = Log::open(&trial.db).map_err(|_| UNAVAILABLE)?;
        let device = db
            .authenticate(&credential_digest(&slot.profile.token))
            .map_err(|_| UNAVAILABLE)?;
        if device != Some(slot.profile.binding.device)
            || !slot
                .reserve(&peer.node, installation)
                .map_err(|_| UNAVAILABLE)?
        {
            return Err(DENIED);
        }
        serde_json::to_vec(&slot.profile).map_err(|_| UNAVAILABLE)
    })
    .await
    .map_err(|_| UNAVAILABLE)??;
    Ok(ws
        .max_message_size(1024)
        .on_upgrade(move |mut socket| async move {
            let _ = socket.send(Message::Binary(bytes.into())).await;
        }))
}

async fn summary(State(trial): State<Arc<Trial>>) -> HttpResult<Json<Value>> {
    tokio::task::spawn_blocking(move || trial.summary())
        .await
        .map_err(|_| UNAVAILABLE)?
        .map(Json)
        .map_err(|_| UNAVAILABLE)
}

fn asset(mime: &'static str, data: &'static str) -> Response {
    ([(header::CONTENT_TYPE, mime)], data).into_response()
}

// Only static strings from our own two test pages enter this template.
fn journal(ridge: bool) -> Html<String> {
    let (place, time, entry, next, to) = if ridge {
        (
            "Marble Ridge",
            "20:47",
            "One last streak of pink across the western peaks.",
            "/lake",
            "Back to the lake",
        )
    } else {
        (
            "Stillwater Lake",
            "19:18",
            "A pair of swifts skims the water just beyond the reeds.",
            "/ridge",
            "Up to the ridge",
        )
    };
    Html(
        include_str!("trial/journal.html")
            .replace("{place}", place)
            .replace("{time}", time)
            .replace("{entry}", entry)
            .replace("{next}", next)
            .replace("{to}", to),
    )
}

// The only variable is the configured HTTPS host, independent of the
// request, any paired profiles and any saved browsing data.
fn zen_sample(trial: &Trial, template: &str) -> Response {
    let source = template.replace("@ORIGIN@", &format!("https://{}", trial.owner.host));
    let mut buffer = b"mozLz40\0".to_vec();
    buffer.extend(lz4_flex::block::compress_prepend_size(source.as_bytes()));
    ([(header::CONTENT_TYPE, "application/octet-stream")], buffer).into_response()
}

// No directory service. Only these regular files can be downloaded from
// the optional standalone release, including after an atomic directory swap.
const REGULAR: [(&str, &str); 5] = [
    (
        "Mellow-Next-Personal.apk",
        "application/vnd.android.package-archive",
    ),
    ("Mellow-Next-Personal-Windows.zip", "application/zip"),
    ("Mellow-Next-Linux-x64.tar.gz", "application/gzip"),
    ("Mellow-Next-Relay-Linux-x64.tar.gz", "application/gzip"),
    ("SHA256SUMS", "text/plain"),
];

const CHECKS: (&str, &str) = (
    "Mellow-Next-Checks.apk",
    "application/vnd.android.package-archive",
);

const CONNECTORS: [(&str, &str); 2] = [
    ("Mellow-Next-1Password-Windows-x64.zip", "application/zip"),
    ("Mellow-Next-1Password-Linux-x64.tar.gz", "application/gzip"),
];

const APPLE: [(&str, &str); 2] = [
    ("Mellow-Next-iOS.zip", "application/zip"),
    ("Mellow-Next-Apple-source.zip", "application/zip"),
];

const SERVER: [(&str, &str); 6] = [
    ("Mellow-Next-Relay-Linux-x64.tar.gz", "application/gzip"),
    ("Mellow-Next-Relay-Linux-arm64.tar.gz", "application/gzip"),
    ("Mellow-Next-Relay-Docker-amd64.tar.gz", "application/gzip"),
    ("Mellow-Next-Relay-Docker-arm64.tar.gz", "application/gzip"),
    ("install.sh", "text/plain"),
    ("SHA256SUMS", "text/plain"),
];

fn download(app: Router, prefix: &str, folder: &Path, name: &str, mime: &str) -> Result<Router> {
    let file = folder.join(name);
    let meta = fs::symlink_metadata(&file)?;
    ensure!(meta.is_file() && meta.len() > 0, "Missing download {name}.");
    Ok(app.route_service(
        &format!("{prefix}/{name}"),
        ServeFile::new_with_mime(file, &mime.parse()?),
    ))
}

fn personal_ready(folder: &Path) -> Result<bool> {
    match fs::symlink_metadata(folder) {
        Ok(meta) => {
            ensure!(
                meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
                "Use a private directory for the personal builds."
            );
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn installer_input(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    ensure!(fs::symlink_metadata(path)?.is_file());
    let mut buffer = Vec::new();
    fs::File::open(path)?
        .take(65_537)
        .read_to_end(&mut buffer)?;
    ensure!((1..=65_536).contains(&buffer.len()));
    Ok(buffer)
}

fn relay_command(host: &str, folder: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    // A shell command can use only the configured authority. Do not copy
    // request headers or per-device data into the program.
    ensure!(
        !host.is_empty()
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c)),
        "Check the download hostname."
    );
    // A new release replaces the whole directory while the relay runs.
    // Never serve a command for a partially published or changed file.
    ensure!(personal_ready(folder)?);
    let script = installer_input(&folder.join("install.sh"))?;
    let manifest = installer_input(&folder.join("SHA256SUMS"))?;
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(&script) {
        write!(digest, "{byte:02x}")?;
    }
    let mut entries = std::str::from_utf8(&manifest)?
        .lines()
        .filter_map(|line| line.strip_suffix("  install.sh"));
    ensure!(entries.next() == Some(digest.as_str()) && entries.next().is_none());
    Ok(include_str!("../../../scripts/install-relay-command.sh.in")
        .trim()
        .replace("@BASE_URL@", &format!("https://{host}/personal/server"))
        .replace("@SHA256@", &digest)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}

fn routes(trial: Arc<Trial>, db: Log, files: &Path) -> Result<Router> {
    let personal = files.join("personal");
    let available = personal_ready(&personal)?;
    let link = if available {
        r#"<a class="personal-link" href="/personal">Personal builds <span aria-hidden="true">→</span></a>"#
    } else {
        ""
    };
    let mut app = Router::new()
        .route(
            "/",
            get(move || async move {
                Html(include_str!("trial/index.html").replace("<!-- standalone -->", link))
            }),
        )
        .route(
            "/page.css",
            get(|| async { asset("text/css", include_str!("trial/page.css")) }),
        )
        .route(
            "/page.js",
            get(|| async { asset("text/javascript", include_str!("trial/page.js")) }),
        )
        .route(
            "/mark.svg",
            get(|| async { asset("image/svg+xml", include_str!("../../../artwork/dusk.svg")) }),
        )
        .route(
            "/mark.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    include_bytes!("../../../artwork/dusk-64.png").as_slice(),
                )
            }),
        )
        .route(
            "/zen-sessions.jsonlz4",
            get(|State(trial): State<Arc<Trial>>| async move {
                zen_sample(&trial, include_str!("trial/zen.json"))
            }),
        )
        .route(
            "/sessionstore.jsonlz4",
            get(|State(trial): State<Arc<Trial>>| async move {
                zen_sample(&trial, include_str!("trial/session.json"))
            }),
        )
        .route(
            "/trail-note.txt",
            get(|| async { "Stillwater Lake\nTwo swifts above the reeds.\n" }),
        )
        .route(
            "/autofill",
            get(|| async { Html(include_str!("trial/autofill.html")) }),
        )
        .route(
            "/field-check",
            get(|| async { Html(include_str!("trial/field.html")) }),
        )
        .route(
            "/field.js",
            get(|| async { asset("text/javascript", include_str!("trial/field.js")) }),
        )
        .route(
            "/storage-check/worker.js",
            get(|| async { asset("text/javascript", include_str!("trial/field-worker.js")) }),
        )
        .route(
            "/compare",
            get(|| async { Html(include_str!("trial/compare.html")) }),
        )
        .route(
            "/compare.js",
            get(|| async { asset("text/javascript", include_str!("trial/compare.js")) }),
        )
        .route(
            "/compare.css",
            get(|| async { asset("text/css", include_str!("trial/compare.css")) }),
        )
        .route("/lake", get(|| async { journal(false) }))
        .route("/ridge", get(|| async { journal(true) }))
        .route(
            "/stillwater.jpg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/jpeg")],
                    include_bytes!("../../../artwork/stillwater.jpg").as_slice(),
                )
            }),
        )
        .route("/status", get(summary))
        .route("/v1/join", get(join))
        .with_state(trial.clone())
        .merge(mellow_relay::router(db).layer(Extension(trial.presence.clone())));
    for (name, mime) in [
        ("Mellow-Next.apk", "application/vnd.android.package-archive"),
        ("Mellow-Next-Windows.zip", "application/zip"),
        ("SHA256SUMS", "text/plain"),
    ] {
        app = download(app, "", files, name, mime)?;
    }
    if available {
        let checks = match personal.join(CHECKS.0).symlink_metadata() {
            Ok(_) => {
                app = download(app, "/personal", &personal, CHECKS.0, CHECKS.1)?;
                include_str!("trial/checks.html")
            }
            Err(error) if error.kind() == ErrorKind::NotFound => "",
            Err(error) => return Err(error.into()),
        };
        let passwords = if CONNECTORS
            .iter()
            .any(|(name, _)| personal.join(name).symlink_metadata().is_ok())
        {
            for (name, mime) in CONNECTORS {
                app = download(app, "/personal", &personal, name, mime)?;
            }
            app = app.route(
                "/personal/1password",
                get(|| async { include_str!("../../../docs/1PASSWORD.md") }),
            );
            include_str!("trial/passwords.html")
        } else {
            ""
        };
        let apple = APPLE
            .iter()
            .any(|(name, _)| personal.join(name).symlink_metadata().is_ok());
        let (cards, instructions) = if apple {
            for (name, mime) in APPLE {
                app = download(app, "/personal", &personal, name, mime)?;
            }
            app = app.route(
                "/personal/apple",
                get(|| async { include_str!("../../../docs/APPLE.md") }),
            );
            (
                include_str!("trial/apple.html"),
                r#"<a href="/personal/apple">Apple test guide</a>"#,
            )
        } else {
            ("", "")
        };
        let server = files.join("server");
        let setup = if personal_ready(&server)? {
            for (name, mime) in SERVER {
                app = download(app, "/personal/server", &server, name, mime)?;
            }
            let host = trial.owner.host.clone();
            let page = move || async move {
                let command = tokio::task::spawn_blocking(move || relay_command(&host, &server))
                    .await
                    .map_err(|_| UNAVAILABLE)?
                    .map_err(|_| UNAVAILABLE)?;
                Ok::<_, StatusCode>(Html(
                    include_str!("trial/server.html").replace("@INSTALL@", &command),
                ))
            };
            app = app
                .route("/personal/server", get(page.clone()))
                .route("/personal/server/", get(page));
            r#"<a class="personal-link" href="/personal/server/">Install a relay on Linux or Docker <span aria-hidden="true">→</span></a>"#
        } else {
            ""
        };
        let start = move || async move {
            Html(
                include_str!("trial/personal.html")
                    .replace("<!-- checks -->", checks)
                    .replace("<!-- passwords -->", passwords)
                    .replace("<!-- server -->", setup)
                    .replace("<!-- apple -->", cards)
                    .replace("<!-- apple instructions -->", instructions),
            )
        };
        app = app
            .route("/personal", get(start))
            .route("/personal/", get(start))
            .route(
                "/personal/setup",
                get(|| async { include_str!("../../../docs/PERSONAL-SYNC.md") }),
            )
            .route(
                "/personal/guide",
                get(|| async { include_str!("../../../docs/BROWSER.md") }),
            );
        for (name, mime) in REGULAR {
            app = download(app, "/personal", &personal, name, mime)?;
        }
    }
    Ok(app.layer(middleware::from_fn_with_state(trial, access)))
}

pub async fn run(root: &Path) -> Result<()> {
    let dir = root.join("peers");
    for folder in [root, &dir] {
        let meta = fs::symlink_metadata(folder)?;
        ensure!(
            meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
            "Use a private test directory."
        );
    }
    let path = dir.join("relay.sqlite");
    let db = Log::open(&path)?;
    let windows = Slot::load(&dir, 1, Platform::Windows)?;
    let android = Slot::load(&dir, 2, Platform::Android)?;
    let owner = Owner::from_status(&access::status().await?, &windows.profile.endpoint)?;
    let w = &windows.profile;
    let a = &android.profile;
    ensure!(
        w.endpoint == a.endpoint
            && w.binding.stream == a.binding.stream
            && w.binding.device != a.binding.device
            && w.key == a.key,
        "Provide two different devices in the same test."
    );
    for p in [w, a] {
        ensure!(
            db.authenticate(&credential_digest(&p.token))? == Some(p.binding.device)
                && db.follow(p.binding.device, p.binding.stream, 0)?.is_ok(),
            "This test profile is inactive."
        );
    }
    let trial = Arc::new(Trial {
        owner,
        windows,
        android,
        db: path,
        presence: Presence::default(),
    });
    let app = routes(trial, db, &root.join("files"))?;
    let socket = root.join("relay.sock");
    let listener = UnixListener::bind(&socket)?;
    println!("Ready for the Windows and Android test.");
    axum::serve(listener, app).await?;
    Ok(())
}
