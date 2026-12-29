//! Only the native comparison build serves these two fixed assets. There
//! are no files on disk to browse, POST handlers or session credentials.
use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::{Next, from_fn},
    response::{Html, IntoResponse},
    routing::get,
};
use std::num::NonZeroU16;
use tokio::{net::TcpListener, task::JoinHandle};

pub struct Guide {
    pub port: NonZeroU16,
    task: JoinHandle<()>,
}

impl Guide {
    pub async fn start(check: bool) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = NonZeroU16::try_from(listener.local_addr()?.port())?;
        let app = routes(port, check);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { port, task })
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const DOCUMENT: &str = include_str!("../../../helpers/ladybird/example.html");
const PHOTO: &[u8] = include_bytes!("../../../artwork/stillwater.jpg");

/// Build the same self-contained document as the native C++ helper. No
/// URL or file name supplied by the user reaches the native web view.
pub fn inline_document() -> Option<String> {
    embed(false)
}

pub fn embed(check: bool) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    const POLICY: &str = include_str!("../../../helpers/ladybird/guide-policy.txt");
    const META: &str = r#"<meta charset="utf-8">"#;
    const IMAGE: &str = r#""/stillwater.jpg""#;
    if DOCUMENT.matches(META).count() != 1 || DOCUMENT.matches(IMAGE).count() != 1 {
        return None;
    }
    let head = format!(
        r#"{META}<meta http-equiv="Content-Security-Policy" content="{}">"#,
        POLICY.trim()
    );
    let src = format!(r#""data:image/jpeg;base64,{}""#, STANDARD.encode(PHOTO));
    Some(document(check).replace(META, &head).replace(IMAGE, &src))
}

fn document(check: bool) -> String {
    if !check {
        return DOCUMENT.into();
    }
    const STATUS: &str = include_str!("../../../helpers/ladybird/guide-check.html");
    DOCUMENT.replace("</html>", &format!("{STATUS}</html>"))
}

fn routes(port: NonZeroU16, check: bool) -> Router {
    let host = HeaderValue::try_from(format!("127.0.0.1:{port}")).unwrap();
    Router::new()
        .route("/case/guide", get(move || async move { Html(document(check)) }))
        .route(
            "/stillwater.jpg",
            get(|| async { ([(header::CONTENT_TYPE, "image/jpeg")], PHOTO) }),
        )
        .layer(from_fn(move |request: Request, next: Next| {
            let allowed = request.uri().authority().is_none()
                && request.uri().query().is_none()
                && request.headers().get_all(header::HOST).iter().eq([&host]);
            async move {
                if !allowed {
                    return StatusCode::NOT_FOUND.into_response();
                }
                let mut reply = next.run(request).await;
                let headers = reply.headers_mut();
                headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(concat!(
                    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; ",
                    "img-src 'self'; connect-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
                )));
                reply
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    #[test]
    fn embedded_page_needs_no_loopback_connection() {
        let html = inline_document().unwrap();
        assert_eq!(html.matches("data:image/jpeg;base64,").count(), 1);
        assert!(html.contains("img-src data:"));
        assert!(html.contains("default-src 'none'"));
        assert!(html.contains("connect-src 'none'"));
        assert!(!html.contains("/stillwater.jpg"));
        assert!(!html.contains("http:") && !html.contains("https:"));
    }

    #[tokio::test]
    async fn only_the_automated_comparison_reports_its_button_positions() {
        let marker = "const next = \"Guide \"";
        assert!(!inline_document().unwrap().contains(marker));
        assert!(embed(true).unwrap().contains(marker));
        let app = routes(NonZeroU16::new(8531).unwrap(), true);
        let request = Request::builder()
            .uri("/case/guide")
            .header(header::HOST, "127.0.0.1:8531")
            .body(Body::empty())
            .unwrap();
        let reply = app.oneshot(request).await.unwrap();
        let html = to_bytes(reply.into_body(), 32000).await.unwrap();
        assert_eq!(html, document(true));
        assert!(document(true).contains(marker));
        assert!(!document(false).contains(marker));
    }

    #[tokio::test]
    async fn only_two_built_in_assets_are_available_on_this_origin() {
        let app = routes(NonZeroU16::new(8531).unwrap(), false);
        let origin = "127.0.0.1:8531";
        let request = |path: &str| Request::builder().uri(path).header(header::HOST, origin);
        for (path, expected) in [
            ("/case/guide", DOCUMENT.as_bytes()),
            ("/stillwater.jpg", PHOTO),
        ] {
            let response = app
                .clone()
                .oneshot(request(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert!(
                response.headers()[header::CONTENT_SECURITY_POLICY]
                    .to_str()
                    .unwrap()
                    .contains("connect-src 'none'")
            );
            assert_eq!(
                to_bytes(response.into_body(), expected.len())
                    .await
                    .unwrap(),
                expected
            );
        }
        for blocked in [
            request("/case/guide?url=other"),
            request("/case/guide").header(header::HOST, origin),
            Request::builder()
                .uri("/case/guide")
                .header(header::HOST, "other.test"),
            Request::builder().uri("/case/guide"),
            request("http://127.0.0.1:8531/case/guide"),
            request("/case/guide").method("POST"),
            request("/"),
            request("/index.html"),
            request("/v1/live"),
        ] {
            let response = app
                .clone()
                .oneshot(blocked.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert!(response.status().is_client_error());
        }
    }
}
