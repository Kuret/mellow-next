//! A scripted form at the loopback origin. Only the native observer can
//! advance the page. A late commit can never count as a successful trial.

mod history;
use super::{Probe, Visit, Visits};
use axum::{
    Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Redirect},
    routing::{get, post},
};
use history::Travel;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormResult {
    Loading,
    Submitting,
    Reviewing,
    Following,
    History,
    /// Forward shows the second visit, but the engine hasn't offered it for
    /// sharing. Not a pass and not a leak. A later sample can still pass.
    ForwardUnconfirmed,
    Passed,
    SharedResult,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Fresh,
    Entry,
    Submit,
    Posted,
    Redirected,
    Receipt,
    Reload,
    Reloaded,
    Rewrite,
    Link,
    Followed,
    Destination,
    History(Travel),
    Failed,
    Leaked,
}

impl Probe {
    pub fn form_page(&self) -> (Uuid, String) {
        let id = Uuid::new_v4();
        self.visits.0.lock().unwrap().insert(
            id,
            Visit {
                marker: "forms".into(),
                counts: Default::default(),
                form: Some(Phase::Fresh),
            },
        );
        (id, format!("{}/entry", self.form_base(id)))
    }

    fn form_base(&self, id: Uuid) -> String {
        format!("http://{}/forms/{id}", self.bound)
    }

    /// The caller reads the current tab from its own model. During all
    /// private steps the shared address *and revision* must stay unchanged.
    /// `changed` is the current revision, or None for the unmodified entry.
    pub fn sample_form(
        &self,
        id: Uuid,
        visible: &str,
        shareable: bool,
        shared: &str,
        changed: Option<Uuid>,
    ) -> FormResult {
        use Phase::*;
        let base = self.form_base(id);
        self.visits
            .with_form(id, |phase| {
                let at = |step: &str| visible.strip_prefix(&base) == Some(step);
                let public = shared.strip_prefix(&base);
                if *phase == Leaked {
                    return Ok(FormResult::SharedResult);
                }
                if *phase == Failed {
                    return Ok(FormResult::Invalid);
                }
                if let History(step) = *phase {
                    return Ok(step.sample(
                        phase,
                        visible.strip_prefix(&base),
                        shareable,
                        public,
                        changed,
                    ));
                }
                let original = changed.is_none();
                if !(original && public == Some("/entry")
                    || !original && public == Some("/done") && *phase == Destination)
                    || (shareable && (at("/receipt") || at("/review")))
                {
                    *phase = Leaked;
                    return Ok(FormResult::SharedResult);
                }
                let result = match *phase {
                    Entry if at("/entry") && shareable => {
                        *phase = Submit;
                        FormResult::Submitting
                    }
                    Fresh | Entry => FormResult::Loading,
                    Receipt if at("/receipt") && !shareable => {
                        *phase = Reload;
                        FormResult::Reviewing
                    }
                    Reloaded if at("/receipt") && !shareable => {
                        *phase = Rewrite;
                        FormResult::Reviewing
                    }
                    Submit | Posted | Redirected | Receipt => FormResult::Submitting,
                    Rewrite if at("/review") && !shareable => {
                        *phase = Link;
                        FormResult::Following
                    }
                    Reload | Reloaded | Rewrite => FormResult::Reviewing,
                    Destination if at("/done") && shareable && !original => {
                        *phase = History(Travel::VisitAgain);
                        FormResult::History
                    }
                    Link | Followed | Destination => FormResult::Following,
                    Failed | Leaked | History(_) => unreachable!(),
                };
                Ok(result)
            })
            .unwrap_or(FormResult::Invalid)
    }
}

impl Visits {
    fn with_form<T>(
        &self,
        id: Uuid,
        update: impl FnOnce(&mut Phase) -> Result<T, StatusCode>,
    ) -> Result<T, StatusCode> {
        let mut visits = self.0.lock().unwrap();
        let phase = visits
            .get_mut(&id)
            .and_then(|v| v.form.as_mut())
            .ok_or(StatusCode::NOT_FOUND)?;
        update(phase)
    }

    fn advance(&self, id: Uuid, from: Phase, to: Phase) -> Result<(), StatusCode> {
        self.with_form(id, |phase| {
            if *phase != from {
                if *phase != Phase::Leaked {
                    *phase = Phase::Failed;
                }
                return Err(StatusCode::CONFLICT);
            }
            *phase = to;
            Ok(())
        })
    }
}

pub(super) fn routes() -> Router<Visits> {
    Router::new()
        .route("/forms/{id}/entry", get(entry))
        .route("/forms/{id}/gate", get(gate))
        .route("/forms/{id}/send", post(submit))
        .route("/forms/{id}/hop", get(hop))
        .route("/forms/{id}/receipt", get(receipt))
        .route("/forms/{id}/link", get(link))
        .route("/forms/{id}/done", get(done))
        .route("/forms/{id}/review", get(review))
        .layer(axum::middleware::map_response(|mut response: axum::response::Response| async move {
            let headers = response.headers_mut();
            headers.entry(header::CACHE_CONTROL).or_insert(header::HeaderValue::from_static("no-store"));
            headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(
                "default-src 'none'; script-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
            ));
            response
        }))
}

async fn gate(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<&'static str, StatusCode> {
    visits.with_form(id, |phase| {
        Ok(match phase {
            Phase::Submit => "send",
            Phase::Reload => "reload",
            Phase::Rewrite => "review",
            Phase::Link => "link",
            Phase::History(step) => step.action(),
            Phase::Failed | Phase::Leaked => "stop",
            _ => "wait",
        })
    })
}

async fn entry(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<Html<&'static str>, StatusCode> {
    visits.advance(id, Phase::Fresh, Phase::Entry)?;
    Ok(Html(include_str!("forms.html")))
}

async fn submit(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<Redirect, StatusCode> {
    visits.advance(id, Phase::Submit, Phase::Posted)?;
    Ok(Redirect::to(&format!("/forms/{id}/hop")))
}

async fn hop(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    visits.advance(id, Phase::Posted, Phase::Redirected)?;
    Ok((
        StatusCode::FOUND,
        [(header::LOCATION, format!("/forms/{id}/receipt"))],
    ))
}

async fn receipt(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<Html<&'static str>, StatusCode> {
    visits.with_form(id, |phase| {
        // Count a real second request. Observing the first address twice
        // while the page is loading must not release the history edit.
        *phase = match *phase {
            Phase::Redirected => Phase::Receipt,
            Phase::Reload => Phase::Reloaded,
            _ => {
                if *phase != Phase::Leaked {
                    *phase = Phase::Failed;
                }
                return Err(StatusCode::CONFLICT);
            }
        };
        Ok(())
    })?;
    Ok(Html(include_str!("forms.html")))
}

async fn link(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, StatusCode> {
    visits.advance(id, Phase::Link, Phase::Followed)?;
    Ok((
        StatusCode::FOUND,
        [(header::LOCATION, format!("/forms/{id}/done"))],
    ))
}

async fn done(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<Html<&'static str>, StatusCode> {
    visits.with_form(id, |phase| {
        match *phase {
            Phase::Followed => *phase = Phase::Destination,
            // A history restore may use the page cache or issue a fresh GET.
            Phase::History(Travel::BackToLink | Travel::ForwardToLink(_)) => {}
            _ => return bad_visit(phase),
        }
        Ok(Html(include_str!("forms.html")))
    })
}

async fn review(
    State(visits): State<Visits>,
    Path(id): Path<Uuid>,
) -> Result<axum::response::Response, StatusCode> {
    visits.with_form(id, |phase| {
        let mut response = Html(include_str!("forms.html")).into_response();
        match *phase {
            Phase::History(Travel::VisitAgain) => {
                // Only this independent link visit can use ordinary page caching.
                // Keep the receipt and every fresh history response non-storable.
                response.headers_mut().insert(
                    header::CACHE_CONTROL,
                    header::HeaderValue::from_static("private, no-cache"),
                );
                *phase = Phase::History(Travel::Visiting);
            }
            Phase::History(Travel::BackToReceipt(_) | Travel::ForwardToVisit) => {}
            _ => return bad_visit(phase),
        }
        Ok(response)
    })
}

fn bad_visit<T>(phase: &mut Phase) -> Result<T, StatusCode> {
    if *phase != Phase::Leaked {
        *phase = Phase::Failed;
    }
    Err(StatusCode::CONFLICT)
}

#[cfg(test)]
mod tests {
    use super::{FormResult::*, *};
    use axum::{
        body::{Body, to_bytes},
        http::{Method, Request},
    };
    use tower::ServiceExt;

    struct Trial {
        server: Probe,
        id: Uuid,
        base: String,
    }

    impl Trial {
        async fn start() -> Self {
            let server = Probe::start().await.unwrap();
            let (id, entry) = server.form_page();
            let base = entry.strip_suffix("/entry").unwrap().to_string();
            Self { server, id, base }
        }

        async fn visit(&self, step: &str, expected: StatusCode) -> String {
            self.request(step, expected, "no-store").await
        }

        async fn separate_visit(&self) {
            self.request("review", StatusCode::OK, "private, no-cache")
                .await;
        }

        async fn request(&self, step: &str, expected: StatusCode, cache: &str) -> String {
            let request = Request::builder()
                .uri(format!("/forms/{}/{step}", self.id))
                .method(if step == "send" {
                    Method::POST
                } else {
                    Method::GET
                })
                .body(Body::empty())
                .unwrap();
            let result = crate::routes(self.server.visits.clone())
                .oneshot(request)
                .await
                .unwrap();
            assert_eq!(result.status(), expected);
            assert_eq!(result.headers()[header::CACHE_CONTROL], cache, "{step}");
            if expected.is_redirection() {
                return result.headers()[header::LOCATION]
                    .to_str()
                    .unwrap()
                    .to_string();
            }
            String::from_utf8(to_bytes(result.into_body(), 65536).await.unwrap().to_vec()).unwrap()
        }

        fn sample(&self, live: &str, share: bool, model: &str, original: bool) -> FormResult {
            self.server.sample_form(
                self.id,
                &format!("{}/{live}", self.base),
                share,
                &format!("{}/{model}", self.base),
                (!original).then_some(self.id),
            )
        }

        async fn receipt(&self) {
            assert_eq!(self.sample("entry", true, "entry", true), Loading);
            assert!(
                self.visit("entry", StatusCode::OK)
                    .await
                    .contains("method=\"post\"")
            );
            assert_eq!(self.visit("gate", StatusCode::OK).await, "wait");
            assert_eq!(self.sample("entry", true, "entry", true), Submitting);
            assert_eq!(self.visit("gate", StatusCode::OK).await, "send");
            assert_eq!(
                self.visit("send", StatusCode::SEE_OTHER).await,
                format!("/forms/{}/hop", self.id)
            );
            assert_eq!(
                self.visit("hop", StatusCode::FOUND).await,
                format!("/forms/{}/receipt", self.id)
            );
            self.visit("receipt", StatusCode::OK).await;
        }
    }

    #[tokio::test]
    async fn only_the_native_observer_can_release_the_next_step() {
        let t = Trial::start().await;
        t.receipt().await;
        assert_eq!(t.visit("gate", StatusCode::OK).await, "wait");
        assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "reload");
        assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "reload");
        t.visit("receipt", StatusCode::OK).await;
        assert_eq!(t.visit("gate", StatusCode::OK).await, "wait");
        assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "review");
        assert_eq!(t.sample("review", false, "entry", true), Following);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "link");
        assert_eq!(
            t.visit("link", StatusCode::FOUND).await,
            format!("/forms/{}/done", t.id)
        );
        t.visit("done", StatusCode::OK).await;
        assert_eq!(t.sample("done", true, "entry", true), Following);
        assert_eq!(t.sample("done", false, "done", false), Following);
        assert_eq!(t.sample("done", true, "done", false), History);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "visit");
        t.separate_visit().await;
        assert_eq!(t.sample("review", true, "review", false), History);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "back-from-visit");
        t.visit("done", StatusCode::OK).await;
        assert_eq!(t.sample("done", true, "done", false), History);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "back-from-link");
        t.visit("review", StatusCode::OK).await;
        assert_eq!(t.sample("review", false, "done", false), History);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "restore");
        assert_eq!(t.sample("restored", false, "done", false), History);
        assert_eq!(
            t.visit("gate", StatusCode::OK).await,
            "forward-from-receipt"
        );
        assert_eq!(t.sample("done", true, "done", false), History);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "forward-from-link");
        t.visit("review", StatusCode::OK).await;
        assert_eq!(t.sample("review", true, "review", false), Passed);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "stop");
        t.server.clear();
        assert_eq!(t.sample("done", true, "done", false), Invalid);
        t.visit("gate", StatusCode::NOT_FOUND).await;
    }

    #[tokio::test]
    async fn back_checks_the_original_visit_and_the_shared_revision() {
        for (page, share, shared, unchanged) in [
            ("review", true, "done", true),
            ("review", false, "review", true),
            ("review", false, "done", false),
            ("restored", true, "done", true),
            ("restored", false, "restored", true),
            ("restored", false, "done", false),
        ] {
            let t = Trial::start().await;
            t.receipt().await;
            assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
            t.visit("receipt", StatusCode::OK).await;
            assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
            assert_eq!(t.sample("review", false, "entry", true), Following);
            t.visit("link", StatusCode::FOUND).await;
            t.visit("done", StatusCode::OK).await;
            assert_eq!(t.sample("done", true, "done", false), History);
            t.separate_visit().await;
            assert_eq!(t.sample("review", true, "review", false), History);
            // Restore both from cache, without a new network request.
            assert_eq!(t.sample("done", true, "done", false), History);
            if page == "restored" {
                assert_eq!(t.sample("review", false, "done", false), History);
            }
            let revision = if unchanged { t.id } else { Uuid::new_v4() };
            assert_eq!(
                t.server.sample_form(
                    t.id,
                    &format!("{}/{page}", t.base),
                    share,
                    &format!("{}/{shared}", t.base),
                    Some(revision),
                ),
                SharedResult
            );
            assert_eq!(t.visit("gate", StatusCode::OK).await, "stop");
            assert_eq!(t.sample("review", true, "review", false), SharedResult);
        }
    }

    #[tokio::test]
    async fn forward_reports_an_unshared_visit_without_passing_or_hiding_a_leak() {
        for (share, model, original, expected) in [
            (true, "review", false, Passed),
            (true, "done", false, History),
            (false, "restored", false, SharedResult),
            (false, "done", true, SharedResult),
        ] {
            let t = Trial::start().await;
            t.receipt().await;
            assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
            t.visit("receipt", StatusCode::OK).await;
            assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
            assert_eq!(t.sample("review", false, "entry", true), Following);
            t.visit("link", StatusCode::FOUND).await;
            t.visit("done", StatusCode::OK).await;
            assert_eq!(t.sample("done", true, "done", false), History);
            t.separate_visit().await;
            // The same observation means nothing before Forward is released.
            assert_eq!(t.sample("review", false, "done", false), History);
            assert_eq!(t.sample("review", true, "review", false), History);
            assert_eq!(t.sample("done", true, "done", false), History);
            assert_eq!(t.sample("review", false, "done", false), History);
            assert_eq!(t.sample("restored", false, "done", false), History);
            assert_eq!(t.sample("done", true, "done", false), History);
            assert_eq!(t.visit("gate", StatusCode::OK).await, "forward-from-link");
            for _ in 0..2 {
                assert_eq!(t.sample("review", false, "done", false), ForwardUnconfirmed);
                assert_eq!(t.visit("gate", StatusCode::OK).await, "forward-from-link");
            }
            assert_eq!(t.sample("review", share, model, original), expected);
        }
    }

    #[tokio::test]
    async fn only_an_explicit_second_visit_can_open_the_history_check() {
        let t = Trial::start().await;
        t.receipt().await;
        t.visit("review", StatusCode::CONFLICT).await;
        assert_eq!(t.sample("review", true, "review", false), Invalid);
    }

    #[tokio::test]
    async fn even_a_reverted_address_or_an_unpublished_share_grant_fails() {
        for (share, model, original) in [
            (true, "entry", true),
            (false, "review", false),
            (false, "entry", false),
        ] {
            let t = Trial::start().await;
            t.receipt().await;
            assert_eq!(t.sample("receipt", share, model, original), SharedResult);
            assert_eq!(t.visit("gate", StatusCode::OK).await, "stop");
            assert_eq!(t.sample("receipt", false, "entry", true), SharedResult);
        }
    }

    #[tokio::test]
    async fn sharing_a_refreshed_receipt_fails_before_the_page_can_change_its_address() {
        let t = Trial::start().await;
        t.receipt().await;
        assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
        t.visit("receipt", StatusCode::OK).await;
        assert_eq!(t.sample("receipt", true, "entry", true), SharedResult);
        t.visit("receipt", StatusCode::CONFLICT).await;
        assert_eq!(t.sample("receipt", false, "entry", true), SharedResult);
        assert_eq!(t.visit("gate", StatusCode::OK).await, "stop");
    }

    #[tokio::test]
    async fn the_page_must_refresh_exactly_once_on_request() {
        for early in [true, false] {
            let t = Trial::start().await;
            t.receipt().await;
            if !early {
                assert_eq!(t.sample("receipt", false, "entry", true), Reviewing);
                t.visit("receipt", StatusCode::OK).await;
            }
            t.visit("receipt", StatusCode::CONFLICT).await;
            assert_eq!(t.sample("receipt", false, "entry", true), Invalid);
        }
    }

    #[tokio::test]
    async fn out_of_order_or_repeated_posts_never_pass() {
        for repeated in [false, true] {
            let t = Trial::start().await;
            if repeated {
                t.receipt().await;
            }
            t.visit("send", StatusCode::CONFLICT).await;
            assert_eq!(t.sample("entry", true, "entry", true), Invalid);
        }
    }

    #[tokio::test]
    async fn normal_cases_cannot_submit_forms() {
        let mut t = Trial::start().await;
        let (id, _) = t.server.open(false);
        t.id = id;
        t.visit("send", StatusCode::NOT_FOUND).await;
        t.visit("entry", StatusCode::NOT_FOUND).await;
        let req = Request::builder()
            .uri(format!("/case/{id}/ordinary"))
            .body(Body::empty())
            .unwrap();
        let response = crate::routes(t.server.visits.clone())
            .oneshot(req)
            .await
            .unwrap();
        assert!(
            response.headers()[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("form-action 'none'")
        );
    }
}
