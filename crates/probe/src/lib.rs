//! A disposable, loopback-only origin shared by the test engines. No route accepts
//! a destination URL, returns sync information or controls the native application.
pub mod blocking;
pub mod budget;
pub mod corpus;
mod forms;
pub mod signin;
pub use forms::FormResult;
#[cfg(feature = "ladybird-guide")]
pub mod guide;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Redirect},
    routing::get,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

#[derive(Default, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counters {
    pub page: u32,
    pub control: u32,
    pub direct: u32,
    pub redirect: u32,
    pub redirected: u32,
    pub ready: u32,
    pub clicks: u32,
    pub leaks: u32,
    pub video: u32,
    pub keystrokes: u32,
    pub stored: u32,
    pub fresh: u32,
    pub restored: u32,
    pub reused_tab: u32,
    pub reused_session: u32,
    pub cosmetic: u32,
    pub scriptlet: u32,
    pub engine_major: u32,
    pub worker_control: u32,
    pub worker_direct: u32,
    pub worker_redirect: u32,
    pub worker_redirected: u32,
    pub worker_done: u32,
    pub worker_result: u32,
    pub worker_error: u32,
    /// Persistent marker confirmed by both the page and the server, with
    /// local storage but no IndexedDB record or session cookie.
    #[serde(skip)]
    pub local_and_cookie_only: u32,
    #[serde(skip)]
    pub storage_read: Option<StorageRead>,
}

/// Presence only, sampled before either cookie is written. The first read
/// after a restart is destructive, so a failed check cannot simply retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageRead {
    local: bool,
    cookie: bool,
    database: bool,
    sent_cookie: bool,
    sent_session: bool,
}

impl Counters {
    pub fn storage_details(&self) -> String {
        let Some(read) = self.storage_read else {
            return "read=unreported".into();
        };
        format!(
            "localStorage={} documentCookie={} indexedDB={} httpCookie={} httpSession={}",
            read.local, read.cookie, read.database, read.sent_cookie, read.sent_session
        )
    }
}

struct Visit {
    marker: String,
    counts: Counters,
    form: Option<forms::Phase>,
}

#[derive(Clone, Default)]
struct Visits(Arc<Mutex<BTreeMap<Uuid, Visit>>>);

impl Visits {
    fn marker(&self, id: Uuid) -> Result<String, StatusCode> {
        self.0
            .lock()
            .unwrap()
            .get(&id)
            .map(|v| v.marker.clone())
            .ok_or(StatusCode::NOT_FOUND)
    }

    fn touch(&self, id: Uuid, edit: impl FnOnce(&mut Counters)) -> Result<Counters, StatusCode> {
        let mut visits = self.0.lock().unwrap();
        let counts = &mut visits.get_mut(&id).ok_or(StatusCode::NOT_FOUND)?.counts;
        edit(counts);
        Ok(*counts)
    }
}

pub const WHEEL: &str = include_str!("wheel.html");

// Opaque black 1x1 PNG. The mobile reader turns it into a 24x24 raster.
pub const SAMPLE_ICON: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5, 1, 1,
    39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

pub struct Probe {
    bound: std::net::SocketAddr,
    visits: Visits,
    task: JoinHandle<()>,
}

impl Probe {
    pub async fn start() -> anyhow::Result<Self> {
        Self::start_at(0).await
    }

    /// A process restart must not silently switch origins. If the assigned
    /// ephemeral port is now in use the check cannot run.
    pub async fn start_at(port: u16) -> anyhow::Result<Self> {
        anyhow::ensure!(port == 0 || port >= 1024);
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let bound = listener.local_addr()?;
        let visits = Visits::default();
        let router = routes(visits.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            bound,
            visits,
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.bound.port()
    }

    pub fn open(&self, isolated: bool) -> (Uuid, String) {
        self.case(if isolated { "isolated" } else { "ordinary" })
    }

    /// Use script and worker paths recognized by the signed extension's
    /// stock lists. No injected test rules and no third-party origin.
    pub fn filter_page(&self) -> (Uuid, String) {
        self.case("filter")
    }

    pub fn linked(&self) -> (Uuid, String) {
        self.case("linked")
    }

    pub fn wheel(&self) -> String {
        self.case("wheel").1
    }

    /// Give each expected storage partition a fixed synthetic label. Two
    /// already-populated isolated stores can otherwise trade places unnoticed.
    pub fn storage(&self, slot: u8) -> (Uuid, String) {
        self.case(&format!("store-{slot}"))
    }

    /// A disposable profile that we close completely between visits.
    /// Distinguish an expiring cookie from one tied to the engine session.
    pub fn saved_storage(&self, slot: u8) -> (Uuid, String) {
        self.case(&format!("saved-{slot}"))
    }

    /// The local interstitial has no subresources. It waits for the dedicated
    /// uBO policy rule before navigating to the first measured page.
    pub fn guarded(&self) -> (Uuid, String) {
        self.case("guard")
    }

    fn case(&self, space: &str) -> (Uuid, String) {
        let id = Uuid::new_v4();
        self.visits.0.lock().unwrap().insert(
            id,
            Visit {
                marker: space.to_owned(),
                counts: Counters::default(),
                form: None,
            },
        );
        (id, format!("http://{}/case/{id}/{space}", self.bound))
    }
    pub fn filter_counters(&self, id: Uuid) -> Option<Counters> {
        let visits = self.visits.0.lock().unwrap();
        let visit = visits.get(&id)?;
        (visit.marker == "filter").then_some(visit.counts)
    }

    pub fn counters(&self, id: Uuid) -> Option<Counters> {
        self.visits.0.lock().unwrap().get(&id).map(|v| v.counts)
    }
    pub fn clear(&self) {
        self.visits.0.lock().unwrap().clear();
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn routes(visits: Visits) -> Router {
    Router::new()
        .route("/case/{id}/{space}", get(page))
        .route("/assets/{id}/control.js", get(control))
        .route("/assets/{id}/sample.png", get(icon))
        .route("/assets/{id}/ads/cbr.js", get(direct))
        .route("/assets/{id}/via/ads/cbr.js", get(redirected))
        .route("/ads/!rotator/{id}/direct", get(worker_direct))
        .route("/ads/!rotator/{id}/via", get(worker_redirected))
        .route("/ads/{id}/banner.js", get(direct))
        .route("/via/{id}", get(redirect))
        .route("/ads/{id}/redirected.js", get(redirected))
        .route("/worker/{id}/{generation}/check.js", get(worker))
        .route("/worker-control/{id}", get(worker_control))
        .route("/worker-via/{id}", get(worker_redirect))
        .route("/ads/{id}/worker-direct", get(worker_direct))
        .route("/ads/{id}/worker-redirected", get(worker_redirected))
        .route("/audit/{id}/{event}", get(audit))
        .layer(axum::middleware::map_response(local_only))
        .merge(forms::routes())
        .with_state(visits)
}

async fn local_only(mut response: axum::response::Response) -> axum::response::Response {
    const POLICY: &str = concat!(
        "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'unsafe-inline'; ",
        "img-src 'self'; connect-src 'self'; worker-src 'self'; media-src 'self' blob:; frame-ancestors 'none'; ",
        "base-uri 'none'; form-action 'none'"
    );
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(POLICY),
    );
    response
}

async fn page(
    State(visits): State<Visits>,
    Path((id, space)): Path<(Uuid, String)>,
    headers: axum::http::HeaderMap,
) -> Result<Html<String>, StatusCode> {
    let expected = visits.marker(id)?;
    if expected == "forms" {
        return Err(StatusCode::NOT_FOUND);
    }
    if space == "guard" && expected == "guard" {
        return Ok(Html(
            include_str!("guard.html").replace("@id", &id.to_string()),
        ));
    }
    if space != expected && !(expected == "guard" && space == "ordinary") {
        return Err(StatusCode::NOT_FOUND);
    }
    if space == "linked" {
        return Ok(Html(include_str!("linked.html").to_owned()));
    }
    if space == "wheel" {
        return Ok(Html(WHEEL.to_owned()));
    }
    let version = headers
        .get(header::USER_AGENT)
        .and_then(|s| s.to_str().ok())
        .and_then(engine_major);
    visits.touch(id, |n| {
        n.page += 1;
        n.storage_read = None;
        n.engine_major = version.unwrap_or_default();
    })?;
    if space == "filter" {
        return Ok(Html(
            include_str!("filter.html").replace("@id", &id.to_string()),
        ));
    }
    Ok(Html(
        include_str!("probe.html")
            .replace(
                "@icon",
                if has_storage_icon(&space) {
                    r#"<link rel="icon" type="image/png" href="/assets/@id/sample.png">"#
                } else {
                    ""
                },
            )
            .replace("@id", &id.to_string())
            .replace("@space", &space),
    ))
}

// Retain the advertised major version only. WebKit's token is the engine build,
// not the Safari app version.
fn engine_major(agent: &str) -> Option<u32> {
    ["Firefox/", "Chrome/", "AppleWebKit/"]
        .into_iter()
        .find_map(|token| {
            let (_, v) = agent.split_once(token)?;
            v.split('.').next()?.parse().ok()
        })
}

fn script(body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/javascript")], body)
}

fn has_storage_icon(marker: &str) -> bool {
    marker.starts_with("store-") || marker.starts_with("saved-")
}

async fn icon(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    if !has_storage_icon(&v.marker(id)?) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(([(header::CONTENT_TYPE, "image/png")], SAMPLE_ICON))
}

async fn control(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    v.touch(id, |n| n.control += 1)?;
    Ok(script("window.controlLoaded=true"))
}
async fn direct(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    v.touch(id, |n| n.direct += 1)?;
    Ok(script("window.directLoaded=true"))
}
async fn redirect(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    v.touch(id, |n| n.redirect += 1)?;
    let destination = if v.marker(id)? == "filter" {
        format!("/assets/{id}/via/ads/cbr.js")
    } else {
        format!("/ads/{id}/redirected.js")
    };
    Ok(Redirect::temporary(&destination))
}
async fn redirected(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    v.touch(id, |n| n.redirected += 1)?;
    Ok(script("window.redirectLoaded=true"))
}

async fn worker(
    State(v): State<Visits>,
    Path((id, _generation)): Path<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, StatusCode> {
    let path = if v.marker(id)? == "filter" {
        "/ads/!rotator/@id/direct"
    } else {
        "/ads/@id/worker-direct"
    };
    Ok((
        [(header::CONTENT_TYPE, "application/javascript")],
        include_str!("worker.js")
            .replace("@direct", path)
            .replace("@id", &id.to_string()),
    ))
}

async fn worker_control(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    v.touch(id, |n| n.worker_control += 1)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn worker_direct(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    v.touch(id, |n| n.worker_direct += 1)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn worker_redirect(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<Redirect, StatusCode> {
    v.touch(id, |n| n.worker_redirect += 1)?;
    let destination = if v.marker(id)? == "filter" {
        format!("/ads/!rotator/{id}/via")
    } else {
        format!("/ads/{id}/worker-redirected")
    };
    Ok(Redirect::temporary(&destination))
}

async fn worker_redirected(
    State(v): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    v.touch(id, |n| n.worker_redirected += 1)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(
    State(v): State<Visits>,
    Path((id, event)): Path<(Uuid, String)>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Counters>, StatusCode> {
    // The test page reports its previous values before writing a cookie.
    // Count a clean or fully restored visit only when the server agrees.
    // Never log or return cookie values.
    let cookies = |prefix: &'static str| {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|header| header.to_str().ok())
            .flat_map(|line| line.split(';'))
            .filter_map(move |pair| pair.trim().strip_prefix(prefix))
    };
    let marker = || cookies("probe=");
    let session = || cookies("visit=");
    let read = match event.as_str() {
        "fresh" => Some([false; 3]),
        name if name.starts_with("restored-") => Some([true; 3]),
        name if name.starts_with("partial-") => {
            let bits: [u8; 3] = name.as_bytes()[8..]
                .try_into()
                .map_err(|_| StatusCode::NOT_FOUND)?;
            if !bits.iter().all(|b| matches!(b, b'0' | b'1')) {
                return Err(StatusCode::NOT_FOUND);
            }
            Some(bits.map(|b| b == b'1'))
        }
        _ => None,
    };
    let visit: fn(&mut Counters) = match event.as_str() {
        "fresh" if session().next().is_some() && v.marker(id)?.starts_with("saved-") => {
            |c| c.leaks += 1
        }
        "fresh" if marker().next().is_none() => |c| c.fresh += 1,
        "fresh" => |_| {},
        "partial-110" => {
            let expected = v.marker(id)?;
            if expected.starts_with("saved-")
                && marker().eq([&expected])
                && session().next().is_none()
            {
                |c| c.local_and_cookie_only += 1
            } else {
                |_| {}
            }
        }
        name if name.starts_with("partial-") => |_| {},
        name if name.starts_with("restored-") => {
            let expected = v.marker(id)?;
            let previous = if expected == "guard" {
                "ordinary"
            } else {
                &expected
            };
            if name.strip_prefix("restored-") == Some(previous) && marker().eq([previous]) {
                if !previous.starts_with("saved-") || session().next().is_none() {
                    |c| c.restored += 1
                } else if session().eq([previous]) {
                    |c| {
                        c.restored += 1;
                        c.reused_session += 1;
                    }
                } else {
                    |c| c.leaks += 1
                }
            } else {
                |_| {}
            }
        }
        "reused-tab" => |c| c.reused_tab += 1,
        "ready" => |c| c.ready += 1,
        "click" => |c| c.clicks += 1,
        "leak" => |c| c.leaks += 1,
        "video" => |c| c.video += 1,
        "type" => |c| c.keystrokes += 1,
        "stored" if v.marker(id)?.starts_with("saved-") => {
            let expected = v.marker(id)?;
            if marker().eq([&expected]) && session().eq([&expected]) {
                |c| c.stored += 1
            } else {
                |_| {}
            }
        }
        "stored" => |c| c.stored += 1,
        "cosmetic" => |c| c.cosmetic += 1,
        "scriptlet" => |c| c.scriptlet += 1,
        "worker-done" => |c| c.worker_done += 1,
        "worker-result" => |c| c.worker_result += 1,
        "worker-error" => |c| c.worker_error += 1,
        "read" => |_| {},
        _ => return Err(StatusCode::NOT_FOUND),
    };
    Ok(Json(v.touch(id, |counts| {
        if let Some([local, cookie, database]) = read {
            counts.storage_read = Some(StorageRead {
                local,
                cookie,
                database,
                sent_cookie: marker().next().is_some(),
                sent_session: session().next().is_some(),
            });
        }
        visit(counts);
    })?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn restart_keeps_the_origin_without_reusing_any_old_route() {
        assert!(Probe::start_at(80).await.is_err());
        let mut server = Probe::start().await.unwrap();
        let port = server.port();
        assert!(port >= 1024);
        assert!(Probe::start_at(port).await.is_err());
        let (old, url) = server.saved_storage(1);
        assert!(url.starts_with(&format!("http://127.0.0.1:{port}/")));
        server.task.abort();
        let _ = (&mut server.task).await;
        let new = Probe::start_at(port).await.unwrap();
        assert_eq!(port, new.port());
        assert!(new.counters(old).is_none());
        let (_, new_url) = new.saved_storage(1);
        assert!(new_url.starts_with(&format!("http://127.0.0.1:{port}/")));
        assert_ne!(url, new_url);
    }

    #[test]
    fn reports_only_the_relevant_version() {
        assert_eq!(
            engine_major("AppleWebKit/537.36 Chrome/158.0.0.0"),
            Some(158)
        );
        assert_eq!(engine_major("Gecko/20100101 Firefox/162.0"), Some(162));
        assert_eq!(engine_major("AppleWebKit/605.1.15"), Some(605));
        assert_eq!(engine_major("unknown"), None);
    }

    #[tokio::test]
    async fn a_storage_report_must_agree_with_the_request_cookie() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.open(false);
        let router = routes(run.visits.clone());
        for (event, cookie, fresh, restored) in [
            ("fresh", "other=unrelated", 1, 0),
            ("fresh", "probe=ordinary", 1, 0),
            ("restored-ordinary", "probe=isolated", 1, 0),
            ("restored-ordinary", "probe=ordinary; probe=isolated", 1, 0),
            ("restored-isolated", "other=probe=isolated", 1, 0),
            ("restored-ordinary", "other=x; probe=ordinary", 1, 1),
            ("restored-isolated", "probe=isolated; other=x", 1, 1),
            ("reused-tab", "probe=isolated", 1, 1),
        ] {
            let req = Request::builder()
                .uri(format!("/audit/{id}/{event}"))
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap();
            let response = router.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let result = run.counters(id).unwrap();
            assert_eq!((result.fresh, result.restored), (fresh, restored));
        }
        assert_eq!(run.counters(id).unwrap().reused_tab, 1);
    }

    #[tokio::test]
    async fn partial_storage_read_preserves_presence_without_counting_a_restore() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.saved_storage(1);
        let router = routes(run.visits.clone());
        for (event, status) in [
            ("partial-101", StatusCode::OK),
            ("partial-11", StatusCode::NOT_FOUND),
            ("partial-11x", StatusCode::NOT_FOUND),
            ("stored", StatusCode::OK),
            ("ready", StatusCode::OK),
        ] {
            let req = Request::builder()
                .uri(format!("/audit/{id}/{event}"))
                .header(
                    header::COOKIE,
                    if event == "partial-101" {
                        "visit=saved-1"
                    } else {
                        "probe=saved-1; visit=saved-1"
                    },
                )
                .body(Body::empty())
                .unwrap();
            assert_eq!(router.clone().oneshot(req).await.unwrap().status(), status);
        }
        let counts = run.counters(id).unwrap();
        assert_eq!(
            (counts.fresh, counts.restored, counts.stored, counts.ready),
            (0, 0, 1, 1)
        );
        assert_eq!(
            counts.storage_details(),
            "localStorage=true documentCookie=false indexedDB=true httpCookie=false httpSession=true"
        );
    }

    #[tokio::test]
    async fn a_partial_restart_needs_the_expected_cookie_and_no_session() {
        let run = Probe::start().await.unwrap();
        let router = routes(run.visits.clone());
        for (cookie, count) in [
            ("probe=saved-1", 1),
            ("", 0),
            ("visit=saved-1; probe=saved-1", 0),
            ("probe=saved-2", 0),
            ("probe=saved-1; probe=saved-1", 0),
        ] {
            let (id, _) = run.saved_storage(1);
            let req = Request::builder()
                .uri(format!("/audit/{id}/partial-110"))
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::OK
            );
            let c = run.counters(id).unwrap();
            assert_eq!(
                (c.restored, c.fresh, c.local_and_cookie_only),
                (0, 0, count)
            );
        }
    }

    #[tokio::test]
    async fn saved_profiles_distinguish_session_cookies_from_persistent_cookies() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.saved_storage(1);
        let router = routes(run.visits.clone());
        for (event, cookie, restored, reused, stored, leaks) in [
            ("fresh", "", 0, 0, 0, 0),
            ("stored", "probe=saved-1", 0, 0, 0, 0),
            ("stored", "visit=saved-1; probe=saved-1", 0, 0, 1, 0),
            (
                "restored-saved-1",
                "probe=saved-1; visit=saved-1",
                1,
                1,
                1,
                0,
            ),
            ("restored-saved-1", "probe=saved-1", 2, 1, 1, 0),
            (
                "restored-saved-1",
                "probe=saved-1; visit=saved-2",
                2,
                1,
                1,
                1,
            ),
            ("fresh", "visit=saved-1", 2, 1, 1, 2),
        ] {
            let req = Request::builder()
                .uri(format!("/audit/{id}/{event}"))
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap();
            let response = router.clone().oneshot(req).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let c = run.counters(id).unwrap();
            assert_eq!(
                (c.fresh, c.restored, c.reused_session, c.stored, c.leaks),
                (1, restored, reused, stored, leaks)
            );
        }
    }

    #[tokio::test]
    async fn only_a_live_comparison_can_open_the_input_check() {
        let run = Probe::start().await.unwrap();
        let (id, url) = run.linked();
        let (ordinary, _) = run.open(false);
        assert!(url.ends_with(&format!("/case/{id}/linked")));
        let router = routes(run.visits.clone());
        let get = |id| {
            let path = format!("/case/{id}/linked");
            router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        };
        assert_eq!(get(ordinary).await.unwrap().status(), StatusCode::NOT_FOUND);
        let response = get(id).await.unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        assert_eq!(body, include_str!("linked.html"));
        run.clear();
        assert_eq!(get(id).await.unwrap().status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn only_filter_cases_use_the_extensions_stock_rules() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.filter_page();
        let (old, _) = run.open(false);
        let router = routes(run.visits.clone());
        let get = |path: String| {
            router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        };
        let body = |response: axum::response::Response| async {
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            String::from_utf8(bytes.to_vec()).unwrap()
        };
        assert_eq!(
            get(format!("/case/{old}/filter")).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let script = format!("/assets/{id}/ads/cbr.js");
        let html = body(get(format!("/case/{id}/filter")).await.unwrap()).await;
        assert!(html.contains(&script));
        let via = get(format!("/via/{id}")).await.unwrap();
        let destination = format!("/assets/{id}/via/ads/cbr.js");
        assert_eq!(via.headers()[header::LOCATION], destination);
        for path in [script, destination] {
            assert_eq!(get(path).await.unwrap().status(), StatusCode::OK);
        }
        let worker = |case| get(format!("/worker/{case}/{}/check.js", Uuid::new_v4()));
        let path = format!("/ads/!rotator/{id}/direct");
        assert!(body(worker(id).await.unwrap()).await.contains(&path));
        assert!(
            body(worker(old).await.unwrap())
                .await
                .contains(&format!("/ads/{old}/worker-direct"))
        );
        let redirect = get(format!("/worker-via/{id}")).await.unwrap();
        let target = format!("/ads/!rotator/{id}/via");
        assert_eq!(redirect.headers()[header::LOCATION], target);
        for path in [path, target] {
            assert_eq!(get(path).await.unwrap().status(), StatusCode::NO_CONTENT);
        }
        assert_eq!(
            run.counters(id),
            Some(Counters {
                page: 1,
                direct: 1,
                redirect: 1,
                redirected: 1,
                worker_direct: 1,
                worker_redirect: 1,
                worker_redirected: 1,
                ..Counters::default()
            })
        );
        assert_eq!(run.filter_counters(old), None);
        assert_eq!(run.filter_counters(id), run.counters(id));
        run.clear();
        assert_eq!(run.filter_counters(id), None);
    }

    #[tokio::test]
    async fn only_live_storage_checks_nominate_a_local_icon() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.storage(3);
        let (saved, _) = run.saved_storage(1);
        let (ordinary, _) = run.open(false);
        let router = routes(run.visits.clone());
        let get = |path: String| {
            router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        };
        for (case, name, linked) in [
            (id, "store-3", true),
            (saved, "saved-1", true),
            (ordinary, "ordinary", false),
        ] {
            let path = format!("/assets/{case}/sample.png");
            let page = get(format!("/case/{case}/{name}")).await.unwrap();
            let html = axum::body::to_bytes(page.into_body(), 32 * 1024)
                .await
                .unwrap();
            assert_eq!(std::str::from_utf8(&html).unwrap().contains(&path), linked);
            let image = get(path).await.unwrap();
            if linked {
                assert_eq!(image.headers()[header::CONTENT_TYPE], "image/png");
                assert_eq!(
                    axum::body::to_bytes(image.into_body(), 100).await.unwrap(),
                    SAMPLE_ICON
                );
            } else {
                assert_eq!(image.status(), StatusCode::NOT_FOUND);
            }
        }
        run.clear();
        assert_eq!(
            get(format!("/assets/{id}/sample.png"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn a_different_isolated_store_cannot_count_as_restored() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.storage(1);
        let router = routes(run.visits.clone());
        for (marker, cookie, count) in [
            ("store-2", "store-2", 0),
            ("store-1", "store-2", 0),
            ("store-1", "store-1", 1),
        ] {
            let request = Request::builder()
                .uri(format!("/audit/{id}/restored-{marker}"))
                .header(header::COOKIE, format!("probe={cookie}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(request).await.unwrap().status(),
                StatusCode::OK
            );
            assert_eq!(run.counters(id).unwrap().restored, count);
        }
        let wrong = Request::builder()
            .uri(format!("/case/{id}/store-2"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(wrong).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn measures_actual_requests_and_forgets_all_cases_on_lock() {
        let run = Probe::start().await.unwrap();
        let (id, _) = run.open(false);
        let router = routes(run.visits.clone());
        let query = |path: String| {
            router
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        };
        for path in [
            format!("/case/{id}/ordinary"),
            format!("/assets/{id}/control.js"),
            format!("/audit/{id}/ready"),
            format!("/audit/{id}/scriptlet"),
        ] {
            assert_eq!(query(path).await.unwrap().status(), StatusCode::OK);
        }
        let redirect = query(format!("/via/{id}")).await.unwrap();
        assert_eq!(
            redirect.headers()[header::LOCATION],
            format!("/ads/{id}/redirected.js")
        );
        assert_eq!(
            run.counters(id),
            Some(Counters {
                page: 1,
                control: 1,
                ready: 1,
                scriptlet: 1,
                redirect: 1,
                ..Counters::default()
            })
        );
        let worker_url = format!("/worker/{id}/{}/check.js", Uuid::new_v4());
        let registration = query(worker_url.clone()).await.unwrap();
        assert_eq!(registration.status(), StatusCode::OK);
        assert_eq!(
            registration.headers()[header::CONTENT_TYPE],
            "application/javascript"
        );
        assert_eq!(
            query(format!("/worker-control/{id}"))
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        let via = query(format!("/worker-via/{id}")).await.unwrap();
        assert_eq!(
            via.headers()[header::LOCATION],
            format!("/ads/{id}/worker-redirected")
        );
        let c = run.counters(id).unwrap();
        assert_eq!(
            (
                c.worker_control,
                c.worker_redirect,
                c.worker_direct,
                c.worker_redirected
            ),
            (1, 1, 0, 0)
        );
        run.clear();
        assert_eq!(
            query(worker_url).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            query(format!("/case/{id}/ordinary"))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
}
