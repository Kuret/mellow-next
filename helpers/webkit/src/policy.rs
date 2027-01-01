//! Only a confirmed main-frame GET may replace a shared address. WebKit
//! also changes its active URI before load-started and during redirects.
mod bridge;
use crate::{Output, filtering::Filtering};
use bridge::Bridge;
use mellow_surface::{WebEvent as Event, web_url};
use std::{cell::RefCell, rc::Rc};
use webkit6::{
    BackForwardListItem, LoadEvent, NavigationAction, NavigationPolicyDecision, NavigationType,
    NetworkError, PolicyDecision, PolicyDecisionType, ResponsePolicyDecision, UserContentManager,
    WebView, prelude::*,
};

#[derive(Default)]
pub struct Navigation {
    bridge: Bridge,
    pending: bool,
    initial_get: Option<bool>,
    response: Option<(String, bool)>,
    traversal: Option<String>,
    local_reload: bool,
    known: std::collections::VecDeque<(BackForwardListItem, String)>,
    address: String,
    generation: u64,
    share: bool,
    can_refresh: bool,
}

impl Navigation {
    pub fn query(&mut self, command: String, callback: impl FnOnce(Option<String>) + 'static) {
        let (send, receive) = async_channel::bounded(1);
        if !self.pending && !self.address.is_empty() {
            self.bridge.query(command, send);
        }
        // Replacing the document drops the sender and cancels the request.
        webkit6::glib::spawn_future_local(async move { callback(receive.recv().await.ok()) });
    }

    pub fn exit_fullscreen(&mut self) {
        self.bridge.exit();
    }

    pub fn disconnect(&mut self) {
        self.bridge = Bridge::default();
    }

    pub fn edited(&mut self) {
        self.can_refresh = false;
    }

    pub fn can_reload(&self, uri: &str) -> bool {
        !self.pending && self.can_refresh && self.share && self.address == uri
    }

    fn intent(&mut self, kind: NavigationType, uri: &str, get: bool, redirect: bool) {
        if redirect {
            return;
        }
        self.traversal = (kind == NavigationType::BackForward && get).then(|| uri.to_owned());
        self.local_reload = kind == NavigationType::Reload && !self.share;
    }

    fn start(&mut self) {
        self.initial_get = None;
        self.response = None;
        self.pending = true;
        self.can_refresh = false;
    }

    // The final response can describe a GET even when the main request
    // submitted a form. No subresource may confer a GET on this navigation.
    fn requested(&mut self, method: Option<&str>) {
        if self.pending {
            self.initial_get = Some(self.initial_get != Some(false) && method == Some("GET"));
        }
    }

    fn responded(&mut self, uri: &str, method: Option<&str>) {
        self.response = Some((uri.to_owned(), method == Some("GET") && web_url(uri)));
    }

    // A restoration from WebKit's page cache need not have an HTTP response.
    // Reuse a GET grant only for this exact navigation item. The same URL
    // may also be the result of a POST in a different history entry.
    fn remember(&mut self, item: Option<BackForwardListItem>) {
        if let Some(item) = item {
            self.known.retain(|(entry, _)| entry != &item);
            if self.share && item.uri().as_deref() == Some(&self.address) {
                self.known.push_front((item, self.address.clone()));
                self.known.truncate(128);
            }
        }
    }

    fn commit(&mut self, uri: &str, item: Option<BackForwardListItem>) -> Option<Event> {
        self.disconnect();
        self.generation += 1;
        self.pending = false;
        let traversal = self.traversal.take();
        // A restored document can still contain unsaved form input.
        // Only a fresh GET may be reloaded after a change in protection.
        self.can_refresh = self.response.is_some() && traversal.is_none();
        // Reloading a receipt is a GET even if the original visit started
        // with a POST. Preserve that decision through any further redirects.
        let local_reload = std::mem::take(&mut self.local_reload);
        let known = || {
            traversal.as_deref() == Some(uri)
                && self
                    .known
                    .iter()
                    .any(|(entry, url)| Some(entry) == item.as_ref() && url == uri)
        };
        self.share = match self.response.take() {
            Some((expected, get)) => {
                !local_reload
                    && (traversal.is_none() || known())
                    && self.initial_get == Some(true)
                    && get
                    && expected.split('#').next() == uri.split('#').next()
            }
            None => known(),
        };
        if !web_url(uri) {
            self.address.clear();
            return None;
        }
        self.address = uri.to_owned();
        self.remember(item);
        Some(Event::Address {
            url: uri.to_owned(),
            share: self.share,
            same_document: false,
        })
    }

    fn same(&mut self, generation: u64, uri: &str) -> Option<Event> {
        if self.pending || self.generation != generation || self.address == uri {
            return None;
        }
        let current = mellow_address::parse_web(&self.address)?;
        let next = mellow_address::parse_web(uri)?;
        if current.origin() != next.origin() {
            return None;
        }
        self.can_refresh = false;
        self.address = uri.to_owned();
        Some(Event::Address {
            url: uri.to_owned(),
            share: self.share,
            same_document: true,
        })
    }
}

fn background(action: &NavigationAction) -> bool {
    action.mouse_button() == 2
        || action.modifiers() & webkit6::gdk::ModifierType::CONTROL_MASK.bits() != 0
}

fn inline(response: &webkit6::URIResponse) -> bool {
    let mut allowed = true;
    if let Some(headers) = response.http_headers() {
        headers.foreach(|name, value| {
            if name.eq_ignore_ascii_case("content-disposition")
                && !value
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("inline"))
            {
                allowed = false;
            }
        });
    }
    allowed
}

fn popup(action: &NavigationAction, out: Output) {
    if action.is_user_gesture()
        && let Some(request) = action.request()
        && request.http_method().as_deref() == Some("GET")
        && let Some(uri) = request.uri().filter(|u| web_url(u))
    {
        out.send(Event::Open {
            url: uri.to_string(),
            background: background(action),
        });
    } else {
        out.send(Event::Refused);
    }
}

fn decide(
    out: Output,
    decision: &PolicyDecision,
    kind: PolicyDecisionType,
    nav: &RefCell<Navigation>,
    filtering: &Filtering,
    downloads: bool,
) -> bool {
    use PolicyDecisionType::*;
    match kind {
        NavigationAction | NewWindowAction => {
            if let Some(action) = decision
                .downcast_ref::<NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
            {
                if action.navigation_type() == NavigationType::FormResubmitted {
                    out.send(Event::Refused);
                    decision.ignore();
                    return true;
                }
                if kind == NewWindowAction
                    || (action.navigation_type() == NavigationType::LinkClicked
                        && !action.is_redirect()
                        && background(&action))
                {
                    popup(&action, out);
                    decision.ignore();
                    return true;
                }
                // An iframe's inline document has no HTTP response. It
                // must never update the top-level URL or its GET grant.
                if action.navigation_type() == NavigationType::Other
                    && !action.is_redirect()
                    && action.request().and_then(|r| r.uri()).as_deref() == Some("about:srcdoc")
                    && !nav.borrow().address.is_empty()
                {
                    decision.use_();
                    return true;
                }
                if let Some(request) = action.request()
                    && let Some(uri) = request.uri().filter(|u| web_url(u))
                {
                    nav.borrow_mut().intent(
                        action.navigation_type(),
                        &uri,
                        request.http_method().as_deref() == Some("GET"),
                        action.is_redirect(),
                    );
                    // WebKitGTK names no frame here. A click, a form and a
                    // redirect of a main load can only mean this page.
                    let kind = action.navigation_type();
                    let main = if action.is_redirect() {
                        nav.borrow().pending
                    } else {
                        matches!(
                            kind,
                            NavigationType::LinkClicked
                                | NavigationType::FormSubmitted
                                | NavigationType::Reload
                        )
                    };
                    if filtering.refuses(&uri, main, action.is_redirect()) {
                        decision.ignore();
                        return true;
                    }
                    decision.use_();
                    return true;
                }
            }
        }
        Response => {
            if let Some(response) = decision.downcast_ref::<ResponsePolicyDecision>()
                && let Some(reply) = response.response()
                && let Some(uri) = reply.uri()
            {
                let top = response.is_main_frame_main_resource();
                if !web_url(&uri) && (top || uri != "about:srcdoc") {
                    out.send(Event::Refused);
                    decision.ignore();
                    return true;
                }
                let method = response.request().and_then(|r| r.http_method());
                if inline(&reply) && response.is_mime_type_supported() {
                    if top {
                        if !filtering.document(&uri) {
                            decision.ignore();
                            return true;
                        }
                        nav.borrow_mut().responded(&uri, method.as_deref());
                    } else {
                        filtering.frame(&uri);
                    }
                    decision.use_();
                    return true;
                }
                if downloads
                    && top
                    && method.as_deref() == Some("GET")
                    && reply.status_code() == 200
                {
                    decision.download();
                    return true;
                }
            }
        }
        _ => {}
    }
    out.send(Event::Refused);
    decision.ignore();
    true
}

/// The first point where WebKitGTK tells the address of the main frame. Its
/// request may be on its way already. Nothing of the answer gets to open.
fn hold(web: &WebView, filtering: &Filtering, redirect: bool) {
    if let Some(uri) = web.uri().filter(|uri| web_url(uri))
        && filtering.starting(&uri, redirect)
    {
        web.stop_loading();
    }
}

fn status(web: &WebView, out: Output) {
    out.send(Event::Loading {
        running: web.is_loading(),
        back: web.can_go_back(),
        forward: web.can_go_forward(),
    });
}

fn title(web: &WebView, nav: &Navigation, out: Output) {
    if nav.pending || Some(nav.address.as_str()) != web.uri().as_deref() {
        return;
    }
    if let Some(title) = web.title() {
        let title: String = title
            .chars()
            .filter(|c| !mellow_address::unsafe_text(*c))
            .take(256)
            .collect();
        if !title.trim().is_empty() {
            out.send(Event::Title {
                url: nav.address.clone(),
                title,
            });
        }
    }
}

fn history(web: &WebView, nav: &RefCell<Navigation>) {
    let mut n = nav.borrow_mut();
    // WebKit can publish a provisional URI before the load starts. Only
    // change the shared address after the live document confirms it.
    if !n.pending
        && !n.address.is_empty()
        && let Some(uri) = web.uri()
        && uri.as_str() != n.address
        && web_url(&uri)
    {
        n.bridge.address();
    }
}

pub fn install(
    web: &WebView,
    manager: &UserContentManager,
    out: Output,
    filtering: Rc<Filtering>,
    downloads: bool,
) -> anyhow::Result<Rc<RefCell<Navigation>>> {
    let state = Rc::new(RefCell::new(Navigation::default()));
    bridge::install(web, manager, state.clone(), out)?;
    let nav = state.clone();
    let filters = filtering.clone();
    web.connect_decide_policy(move |_, d, k| decide(out, d, k, &nav, &filters, downloads));
    let nav = state.clone();
    web.connect_resource_load_started(move |web, resource, request| {
        if web.main_resource().as_ref() == Some(resource) {
            nav.borrow_mut().requested(request.http_method().as_deref());
        }
    });
    web.connect_create(move |_, action| {
        popup(action, out);
        None
    });
    let nav = state.clone();
    web.connect_title_notify(move |web| title(web, &nav.borrow(), out));
    let nav = state.clone();
    web.connect_uri_notify(move |web| history(web, &nav));
    web.connect_is_loading_notify(move |web| status(web, out));
    let navigation = state.clone();
    web.connect_load_changed(move |web, stage| {
        match stage {
            LoadEvent::Started => {
                state.borrow_mut().start();
                hold(web, &filtering, false);
            }
            LoadEvent::Redirected => hold(web, &filtering, true),
            LoadEvent::Committed => {
                let uri = web.uri().unwrap_or_default();
                let item = web.back_forward_list().and_then(|list| list.current_item());
                let event = state.borrow_mut().commit(&uri, item);
                let Some(event) = event else {
                    web.stop_loading();
                    out.send(Event::Refused);
                    return;
                };
                out.send(event);
                filtering.committed(&uri);
            }
            LoadEvent::Finished => {
                state.borrow_mut().pending = false;
                history(web, &state);
                title(web, &state.borrow(), out);
            }
            _ => {}
        }
        status(web, out);
    });
    web.connect_load_failed(move |_, _, uri, error| {
        if !error.matches(NetworkError::Cancelled)
            && !error.matches(webkit6::PolicyError::FrameLoadInterruptedByPolicyChange)
            && web_url(uri)
        {
            out.send(Event::Failure {
                url: uri.to_owned(),
                code: -2,
            });
        }
        true
    });
    web.connect_web_process_terminated(move |web, _| {
        if let Some(uri) = web.uri().filter(|u| web_url(u)) {
            out.send(Event::Failure {
                url: uri.to_string(),
                code: -1,
            });
        }
    });
    web.connect_authenticate(move |_, request| {
        request.cancel();
        out.send(Event::Refused);
        true
    });
    web.connect_permission_request(move |_, request| {
        request.deny();
        out.send(Event::Refused);
        true
    });
    web.connect_script_dialog(move |_, _| {
        out.send(Event::Refused);
        true
    });
    web.connect_print(move |_, _| {
        out.send(Event::Refused);
        true
    });
    web.connect_show_notification(|_, _| true);
    Ok(navigation)
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "https://example.test/a";
    const B: &str = "https://example.test/b";
    #[test]
    fn only_a_matching_get_can_follow_the_tab() {
        for (request, method, result) in [
            (A, Some("GET"), true),
            (B, Some("GET"), false),
            (A, Some("POST"), false),
            (A, None, false),
        ] {
            let mut n = Navigation::default();
            n.start();
            n.requested(Some("GET"));
            n.responded(request, method);
            assert!(
                matches!(n.commit(&format!("{A}#here"),None),Some(Event::Address{share,same_document:false,..}) if share==result)
            );
            assert!(
                matches!(n.same(n.generation,B),Some(Event::Address{share,same_document:true,..}) if share==result)
            );
        }
    }

    #[test]
    fn redirects_cannot_turn_post_or_missing_requests_into_shared_addresses() {
        for methods in [
            vec![],
            vec![None],
            vec![Some("POST")],
            vec![Some("POST"), Some("GET")],
        ] {
            let mut n = Navigation::default();
            n.start();
            for method in methods {
                n.requested(method);
            }
            n.responded(A, Some("GET"));
            assert!(matches!(
                n.commit(A, None),
                Some(Event::Address { share: false, .. })
            ));
            assert!(!n.can_reload(A));
            assert!(matches!(
                n.same(n.generation, B),
                Some(Event::Address { share: false, .. })
            ));
        }
    }

    #[test]
    fn a_refresh_and_its_redirects_require_an_original_get() {
        for method in ["GET", "POST"] {
            let mut n = Navigation::default();
            n.start();
            n.requested(Some(method));
            n.responded(A, Some("GET"));
            n.commit(A, None);
            n.intent(NavigationType::Reload, A, true, false);
            n.start();
            n.requested(Some("GET"));
            n.intent(NavigationType::Other, B, true, true);
            n.responded(B, Some("GET"));
            n.commit(B, None);
            assert_eq!(n.share, method == "GET");
            n.intent(NavigationType::LinkClicked, B, true, false);
            n.start();
            n.requested(Some("GET"));
            n.responded(B, Some("GET"));
            n.commit(B, None);
            assert!(n.share);
        }
    }

    #[test]
    fn shield_refresh_requires_an_unedited_fresh_get() {
        let mut n = Navigation::default();
        for method in [Some("POST"), None, Some("GET")] {
            n.start();
            n.requested(Some("GET"));
            n.responded(A, method);
            assert!(!n.can_reload(A));
            n.commit(A, None);
            assert_eq!(n.can_reload(A), method == Some("GET"));
            assert!(!n.can_reload(B));
            n.edited();
            assert!(!n.can_reload(A));
            n.same(n.generation, B);
            assert!(!n.can_reload(B));
        }
        n.start();
        n.requested(Some("GET"));
        n.responded(B, Some("GET"));
        n.commit(B, None);
        assert!(n.can_reload(B));
        n.same(n.generation, A);
        assert!(!n.can_reload(A));
        n.start();
        n.traversal = Some(B.into());
        n.requested(Some("GET"));
        n.responded(B, Some("GET"));
        n.commit(B, None);
        assert!(!n.can_reload(B));
    }

    #[test]
    fn a_late_history_callback_cannot_rename_a_new_document() {
        let mut n = Navigation::default();
        n.start();
        n.requested(Some("GET"));
        n.responded(A, Some("GET"));
        n.commit(A, None);
        let old = n.generation;
        assert!(n.same(old, "https://other.test/b").is_none());
        n.start();
        assert!(n.same(old, B).is_none());
        assert!(matches!(
            n.commit(A, None),
            Some(Event::Address { share: false, .. })
        ));
        assert!(n.same(old, B).is_none());
        assert!(n.commit("file:///tmp/x", None).is_none());
    }
}
