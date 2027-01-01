use super::{Answer, FIXTURES, Fixture, Limits, Lists, Names, Request, Role, fixture};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{FromRequestParts, State, WebSocketUpgrade},
    http::{HeaderValue, StatusCode, Uri, header, request::Parts},
    response::{Html, IntoResponse, Redirect, Response},
};
use futures_util::stream;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{oneshot, watch},
};
use uuid::Uuid;

/// Requests that the page doesn't wait for get this long to arrive.
const SETTLE: Duration = Duration::from_millis(400);
const MISSING: &str = "never arrived";
const LATE: Duration = Duration::from_secs(2);

/// One opened fixture page.
#[derive(Clone, Debug)]
pub struct Visit {
    pub id: Uuid,
    pub fixture: &'static Fixture,
    pub url: String,
}

/// One request that reached the site.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub host: String,
    /// The path after the visit, with its query.
    pub file: String,
    /// `Sec-Fetch-Dest`, if the engine sends it.
    pub destination: Option<String>,
    pub at: Instant,
}

struct Record {
    fixture: &'static Fixture,
    seen: Vec<Seen>,
    notes: BTreeMap<String, String>,
    released: watch::Sender<bool>,
    holding: bool,
}

struct Shared {
    names: Names,
    /// Pages are on the first port, `ads` and `frame` on the second one.
    ports: [u16; 2],
    visits: Mutex<BTreeMap<Uuid, Record>>,
}

/// The server. It runs on a thread of its own, so a test needs no runtime.
pub struct Site {
    shared: Arc<Shared>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Shared {
    fn origin(&self, role: Role) -> String {
        let port = self.ports[usize::from(matches!(role, Role::Ads | Role::Frame))];
        format!("http://{}:{port}", self.names.host(role))
    }

    fn url(&self, visit: Uuid, fixture: &Fixture, role: Role, file: &str) -> String {
        format!("{}/{}/{visit}/{file}", self.origin(role), fixture.name)
    }

    fn open(&self, fixture: &'static Fixture) -> Visit {
        let id = Uuid::new_v4();
        let record = Record {
            fixture,
            seen: Vec::new(),
            notes: BTreeMap::new(),
            released: watch::channel(!fixture.holds).0,
            holding: false,
        };
        self.visits.lock().unwrap().insert(id, record);
        Visit {
            id,
            fixture,
            url: self.url(id, fixture, fixture.role, fixture.query),
        }
    }

    fn with<T>(&self, visit: Uuid, read: impl FnOnce(&mut Record) -> T) -> Option<T> {
        self.visits.lock().unwrap().get_mut(&visit).map(read)
    }

    fn problems(&self, visit: Uuid, filtering: bool, limits: &Limits) -> Vec<String> {
        self.with(visit, |record| {
            let mut problems = Vec::new();
            for part in record.fixture.parts {
                let name = format!("{}/{}", record.fixture.name, part.name);
                let limit = limits.find(record.fixture, part).filter(|_| filtering);
                let (value, arrives) = match limit {
                    Some(limit) => limit.expected(part),
                    None if filtering => {
                        let arrives = |r: Request| r.answer == Answer::Allow;
                        (part.on, part.request.map(arrives))
                    }
                    None => (part.off, part.request.map(|_| true)),
                };
                if !value.is_empty() {
                    let got = record.notes.get(part.name).map_or("nothing", |v| v);
                    if got != value {
                        problems.push(format!("{name}: the page saw {got}, expected {value}"));
                    }
                }
                let Some(request) = part.request else {
                    continue;
                };
                if request.answer == Answer::Stop && filtering && value.is_empty() {
                    if !record.notes.is_empty() {
                        problems.push(format!("{name}: the page ran"));
                    }
                    // Even under a limit, a stopped page may ask for no more.
                    let more = record.seen.iter().filter(|s| s.file != request.file);
                    let more: Vec<_> = more.map(|s| s.file.as_str()).collect();
                    if !more.is_empty() {
                        problems.push(format!("{name}: it also asked for {more:?}"));
                    }
                }
                let Some(arrives) = arrives else {
                    continue;
                };
                let host = self.names.host(request.role);
                let arrived = |s: &Seen| s.host == host && s.file == request.file;
                if record.seen.iter().any(arrived) != arrives {
                    let text = if arrives { MISSING } else { "arrived" };
                    problems.push(format!("{name}: the request for {:?} {text}", request.file));
                }
            }
            problems
        })
        .unwrap_or_else(|| vec!["unknown visit".into()])
    }

    fn complete(record: &Record) -> bool {
        let reported = |p: &super::Part| p.off.is_empty() || record.notes.contains_key(p.name);
        record.fixture.parts.iter().all(reported)
    }
}

impl Site {
    /// One site for all tests in this process.
    pub fn shared() -> &'static Self {
        static SITE: OnceLock<Site> = OnceLock::new();
        SITE.get_or_init(|| Self::start(Names::default()).expect("a loopback port"))
    }

    pub fn start(names: Names) -> Result<Self> {
        Self::start_at(names, [0; 2])
    }

    /// Fixed ports, for a device that reaches this machine by forwarded ports.
    pub fn start_at(names: Names, ports: [u16; 2]) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let bind = |port| runtime.block_on(TcpListener::bind(("127.0.0.1", port)));
        let listeners = [bind(ports[0])?, bind(ports[1])?];
        let shared = Arc::new(Shared {
            names,
            ports: [
                listeners[0].local_addr()?.port(),
                listeners[1].local_addr()?.port(),
            ],
            visits: Mutex::default(),
        });
        let (stop, stopped) = oneshot::channel();
        let router = Router::new().fallback(serve).with_state(shared.clone());
        let thread = thread::Builder::new()
            .name("fixtures".into())
            .spawn(move || {
                runtime.block_on(async move {
                    for listener in listeners {
                        tokio::spawn(axum::serve(listener, router.clone()).into_future());
                    }
                    let _ = stopped.await;
                })
            })?;
        Ok(Self {
            shared,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn lists(&self) -> Lists {
        Lists::new(self.shared.names)
    }

    pub fn updated_lists(&self) -> Lists {
        Lists::updated(self.shared.names)
    }

    pub fn names(&self) -> Names {
        self.shared.names
    }

    pub fn ports(&self) -> [u16; 2] {
        self.shared.ports
    }

    pub fn origin(&self, role: Role) -> String {
        self.shared.origin(role)
    }

    /// A new visit. Its address works once the engine opens it.
    pub fn open(&self, name: &str) -> Visit {
        self.shared.open(fixture(name))
    }

    /// The address and the asking document of one part, for asking the core.
    pub fn request(&self, visit: &Visit, request: &Request) -> (String, String) {
        let url = |role, file| self.shared.url(visit.id, visit.fixture, role, file);
        let source = match request.source {
            Some((role, file)) => url(role, file),
            None if request.kind == mellow_blocking::Kind::Document => String::new(),
            None => visit.url.clone(),
        };
        (url(request.role, request.file), source)
    }

    /// Everything that arrived for this visit, except the page's own reports.
    pub fn seen(&self, visit: &Visit) -> Vec<Seen> {
        self.shared
            .with(visit.id, |r| r.seen.clone())
            .unwrap_or_default()
    }

    /// What the page reported, by part.
    pub fn notes(&self, visit: &Visit) -> BTreeMap<String, String> {
        self.shared
            .with(visit.id, |r| r.notes.clone())
            .unwrap_or_default()
    }

    /// Wait until the page has reported every part. `error` may end it early.
    pub fn wait(
        &self,
        visit: &Visit,
        limit: Duration,
        mut error: impl FnMut() -> Option<String>,
    ) -> Result<()> {
        self.until(limit, visit, Shared::complete, &mut error)
    }

    /// Wait until the engine asks for the page. Starting a helper takes longer
    /// on a busy machine, and says nothing about the page.
    pub fn requested(
        &self,
        visit: &Visit,
        limit: Duration,
        mut error: impl FnMut() -> Option<String>,
    ) -> Result<()> {
        self.until(limit, visit, |r| !r.seen.is_empty(), &mut error)
    }

    /// Wait until a page that `holds` has its response but no script yet.
    pub fn holding(&self, visit: &Visit, limit: Duration) -> Result<()> {
        ensure!(visit.fixture.holds, "{} never holds", visit.fixture.name);
        self.until(limit, visit, |r| r.holding, &mut || None)
    }

    fn until(
        &self,
        limit: Duration,
        visit: &Visit,
        ready: impl Fn(&Record) -> bool,
        error: &mut dyn FnMut() -> Option<String>,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            if self
                .shared
                .with(visit.id, |r| ready(r))
                .context("unknown visit")?
            {
                return Ok(());
            }
            if let Some(error) = error() {
                bail!("{}: {error}", visit.fixture.name);
            }
            ensure!(
                start.elapsed() < limit,
                "{} is not ready. Reported: {:?}. Arrived: {:?}",
                visit.fixture.name,
                self.notes(visit),
                self.seen(visit).iter().map(|s| &s.file).collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Send the rest of a page that `holds`.
    pub fn release(&self, visit: &Visit) {
        self.shared
            .with(visit.id, |r| r.released.send_replace(true));
    }

    /// The helper asked for a new tab. Count it as the popup's request,
    /// because no helper loads it by itself.
    pub fn opened(&self, visit: &Visit, url: &str) {
        let Some((host, file)) = split(url, visit.id) else {
            return;
        };
        self.shared.with(visit.id, |r| {
            r.seen.push(Seen {
                method: "GET".into(),
                host,
                file,
                destination: None,
                at: Instant::now(),
            })
        });
    }

    /// Whether something that should arrive is still missing. Events of the
    /// helper, such as a new tab, can follow the page's own report.
    pub fn missing(&self, visit: &Visit, filtering: bool, limits: &Limits) -> bool {
        let problems = self.shared.problems(visit.id, filtering, limits);
        problems.iter().any(|p| p.ends_with(MISSING))
    }

    /// Compare the visit with what should happen. `filtering` is false for a
    /// run without rules and for a site that is switched off.
    pub fn check(&self, visit: &Visit, filtering: bool, limits: &Limits) -> Result<()> {
        thread::sleep(SETTLE);
        let start = Instant::now();
        loop {
            let problems = self.shared.problems(visit.id, filtering, limits);
            if problems.is_empty() {
                return Ok(());
            }
            // Only something still missing can get better.
            let late = problems.iter().all(|p| p.ends_with(MISSING));
            ensure!(late && start.elapsed() < LATE, "{}", problems.join("\n"));
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The host and the file of an address that belongs to this visit.
fn split(url: &str, visit: Uuid) -> Option<(String, String)> {
    let (_, rest) = url.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let (_, file) = path.split_once(&format!("{visit}/"))?;
    Some((host.split(':').next()?.to_owned(), file.to_owned()))
}

async fn serve(State(site): State<Arc<Shared>>, mut parts: Parts, body: Body) -> Response {
    let mut response = match route(&site, &mut parts, body).await {
        Ok(response) => response,
        Err(status) => status.into_response(),
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// The value of a query field. The fixtures only use plain ASCII words, and
/// URLSearchParams writes a space as `+`.
fn field(uri: &Uri, name: &str) -> Option<String> {
    let value = uri
        .query()?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)?
        .1;
    let text = value.replace('+', " ").replace("%3D", "=");
    Some(
        text.replace("%26", "&")
            .replace("%2F", "/")
            .replace("%3A", ":"),
    )
}

async fn route(site: &Arc<Shared>, parts: &mut Parts, body: Body) -> Result<Response, StatusCode> {
    let uri = parts.uri.clone();
    let path: Vec<_> = uri.path().trim_start_matches('/').splitn(3, '/').collect();
    let (name, visit, file) = match path[..] {
        // For adapters whose tests are not in Rust.
        ["suite.json"] => return Ok(Json(suite(site)).into_response()),
        ["rules", list] => return rules(site, list).ok_or(StatusCode::NOT_FOUND),
        ["open", name] => {
            let fixture = FIXTURES.iter().find(|f| f.name == name);
            let visit = site.open(fixture.ok_or(StatusCode::NOT_FOUND)?);
            return Ok(Json(json!({ "visit": visit.id, "url": visit.url })).into_response());
        }
        ["visit", visit, action] => {
            let visit = visit.parse().map_err(|_| StatusCode::NOT_FOUND)?;
            return control(site, visit, action, &uri).ok_or(StatusCode::NOT_FOUND);
        }
        [name, visit, file] => (name, visit, file),
        _ => return Err(StatusCode::NOT_FOUND),
    };
    let visit: Uuid = visit.parse().map_err(|_| StatusCode::NOT_FOUND)?;
    let fixture = site
        .with(visit, |r| r.fixture)
        .filter(|f| f.name == name)
        .ok_or(StatusCode::NOT_FOUND)?;
    match file {
        "note" => {
            let part = field(&uri, "part").ok_or(StatusCode::BAD_REQUEST)?;
            let value = field(&uri, "value").ok_or(StatusCode::BAD_REQUEST)?;
            site.with(visit, |r| r.notes.insert(part, value));
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        "state" => {
            let state = site.with(
                visit,
                |r| json!({ "complete": Shared::complete(r), "notes": r.notes }),
            );
            return Ok(Json(state).into_response());
        }
        _ => {}
    }
    let header = |name: &str| Some(parts.headers.get(name)?.to_str().ok()?.to_owned());
    let host = header("host").unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default().to_owned();
    let whole = match uri.query() {
        Some(query) => format!("{file}?{query}"),
        None => file.to_owned(),
    };
    let seen = Seen {
        method: parts.method.to_string(),
        host: host.clone(),
        file: whole,
        destination: header("sec-fetch-dest"),
        at: Instant::now(),
    };
    site.with(visit, |r| r.seen.push(seen));

    let fill = |text: &str| {
        let place = |role| format!("'{}'", site.url(visit, fixture, role, ""));
        let here = host_role(site.names, fixture, &host);
        text.replace("@lib", include_str!("pages/lib.js"))
            .replace("'@here'", &place(here))
            .replace("'@home'", &place(fixture.role))
            .replace("'@ads'", &place(Role::Ads))
            .replace("'@far'", &place(Role::Frame))
    };
    if file.is_empty() {
        let html = fill(fixture.html);
        return Ok(match html.split_once("<!--hold-->") {
            Some((head, rest)) => held(site, visit, head, rest),
            None => Html(html).into_response(),
        });
    }
    if file.ends_with("-socket") {
        let upgrade = WebSocketUpgrade::from_request_parts(parts, site)
            .await
            .map_err(|_| StatusCode::UPGRADE_REQUIRED)?;
        return Ok(upgrade.on_upgrade(|mut socket| async move {
            while let Some(Ok(_)) = socket.recv().await {}
        }));
    }
    // `hop-page-x` is on the page's host, `hop-ads-x` on the third party's.
    if let Some(rest) = file.strip_prefix("hop-page-") {
        let next = site.url(visit, fixture, Role::Ads, &format!("hop-ads-{rest}"));
        return Ok(Redirect::temporary(&next).into_response());
    }
    if let Some(rest) = file.strip_prefix("hop-ads-") {
        let next = site.url(visit, fixture, Role::Ads, rest);
        return Ok(Redirect::temporary(&next).into_response());
    }
    if name == "navigation" && file.ends_with(".html") {
        if file == "post.html"
            && (parts.method != axum::http::Method::POST
                || axum::body::to_bytes(body, 64).await.ok().as_deref()
                    != Some(b"via=form".as_slice()))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        return Ok(Html(fill(fixture.html)).into_response());
    }
    let typed = |mime: &'static str, body: Bytes| {
        Ok(([(header::CONTENT_TYPE, mime)], body).into_response())
    };
    const SCRIPT: &str = "text/javascript";
    match file {
        "worker.js" => {
            return typed(SCRIPT, fill(include_str!("pages/worker.js")).into());
        }
        "service.js" => {
            return typed(SCRIPT, fill(include_str!("pages/service.js")).into());
        }
        "cross.html" | "same.html" => {
            return Ok(Html(fill(include_str!("pages/frame.html"))).into_response());
        }
        "inner.html" => return Ok(Html(fill(include_str!("pages/inner.html"))).into_response()),
        _ => {}
    }
    match file.rsplit_once('.').map(|(_, kind)| kind) {
        Some("js") => typed(SCRIPT, "self.mellowRan = true".into()),
        Some("css") => typed("text/css", ".mellow-unused { color: red }".into()),
        Some("png") => typed("image/png", crate::SAMPLE_ICON.into()),
        Some("ttf") => typed("font/ttf", include_bytes!("square.ttf").as_slice().into()),
        Some("wav") => typed("audio/wav", silence().into()),
        Some("json") => Ok(Json(json!({ "query": uri.query() })).into_response()),
        Some("svg") => typed(
            "image/svg+xml",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="7" height="7"/>"#.into(),
        ),
        Some("html") => Ok(Html(include_str!("pages/alive.html")).into_response()),
        _ if file.ends_with("-ping") => Ok(StatusCode::NO_CONTENT.into_response()),
        _ => Err(StatusCode::NOT_FOUND),
    }
}

/// Which role a document on this host plays. Frames from another site must
/// report to their own origin.
fn host_role(names: Names, fixture: &Fixture, host: &str) -> Role {
    if host != names.host(fixture.role) && host == names.host(Role::Frame) {
        Role::Frame
    } else {
        fixture.role
    }
}

/// Send the head of the page and keep the response open until the release.
fn held(site: &Arc<Shared>, visit: Uuid, head: &str, rest: &str) -> Response {
    let Some(mut released) = site.with(visit, |r| r.released.subscribe()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (send, body) = tokio::sync::mpsc::channel::<Bytes>(2);
    // Some engines buffer a short response before they show it.
    let head = format!("{head}<!--{}-->", " ".repeat(4096));
    let rest = rest.to_owned();
    let site = site.clone();
    tokio::spawn(async move {
        if send.send(head.into()).await.is_err() {
            return;
        }
        site.with(visit, |r| r.holding = true);
        if released.wait_for(|released| *released).await.is_ok() {
            let _ = send.send(rest.into()).await;
        }
    });
    let chunks = stream::unfold(body, |mut body| async {
        let chunk = body.recv().await?;
        Some((Ok::<_, std::convert::Infallible>(chunk), body))
    });
    Html(Body::from_stream(chunks)).into_response()
}

/// A tenth of a second of silence, 8-bit mono at 8 kHz.
fn silence() -> Vec<u8> {
    let samples = 800u32;
    let mut wav = Vec::from(*b"RIFF");
    wav.extend((36 + samples).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(8000u32.to_le_bytes());
    wav.extend(8000u32.to_le_bytes());
    wav.extend(b"\x01\0\x08\0data");
    wav.extend(samples.to_le_bytes());
    wav.resize(wav.len() + samples as usize, 128);
    wav
}

fn rules(site: &Shared, list: &str) -> Option<Response> {
    let (lists, name) = match list.strip_prefix("updated-") {
        Some(name) => (Lists::updated(site.names), name),
        None => (Lists::new(site.names), list),
    };
    let text = match name {
        "standard.txt" => lists.standard,
        "trusted.txt" => lists.trusted,
        "stop.txt" => lists.stop,
        _ => return None,
    };
    Some(text.into_response())
}

fn suite(site: &Shared) -> serde_json::Value {
    let fixtures: Vec<_> = FIXTURES
        .iter()
        .map(|f| {
            let parts: Vec<_> = f.parts.iter().map(|p| p.name).collect();
            json!({ "name": f.name, "clicks": f.clicks, "holds": f.holds, "parts": parts })
        })
        .collect();
    json!({
        "fixtures": fixtures,
        "switch": site.names.host(Role::Switch),
        "shop": site.names.host(Role::Shop),
    })
}

/// `/visit/<id>/state`, `/release`, `/opened?url=` and
/// `/check?filtering=on|off&engine=<name>`.
fn control(site: &Shared, visit: Uuid, action: &str, uri: &Uri) -> Option<Response> {
    match action {
        "state" => {
            let state = site.with(visit, |r| {
                let seen: Vec<_> = r.seen.iter().map(|s| (&s.host, &s.file)).collect();
                json!({
                    "complete": Shared::complete(r), "holding": r.holding,
                    "notes": r.notes, "seen": seen,
                })
            })?;
            Some(Json(state).into_response())
        }
        "release" => {
            site.with(visit, |r| r.released.send_replace(true))?;
            Some(StatusCode::NO_CONTENT.into_response())
        }
        "opened" => {
            let (host, file) = split(&field(uri, "url")?, visit)?;
            site.with(visit, |r| {
                r.seen.push(Seen {
                    method: "GET".into(),
                    host,
                    file,
                    destination: None,
                    at: Instant::now(),
                })
            })?;
            Some(StatusCode::NO_CONTENT.into_response())
        }
        "check" => {
            let limits = match field(uri, "engine") {
                Some(engine) => Limits::of(&engine)?,
                None => Limits::none(),
            };
            let on = field(uri, "filtering").as_deref() != Some("off");
            Some(Json(site.problems(visit, on, &limits)).into_response())
        }
        _ => None,
    }
}
