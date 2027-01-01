//! Commit signals come only from the main-frame delegate. The isolated
//! script can report a real edit but cannot supply a URL or page contents.
use super::{Blocking, Network, Site, address};
use crate::page::{
    native::{Changes, Endpoint},
    webkit::{filtering::script, rules::SpaceRules},
};
use mellow_host::WebEvent;
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSString};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentWorld, WKScriptMessage, WKScriptMessageHandler,
    WKUserContentController, WKWebView, WKWebViewConfiguration,
};
use std::{cell::RefCell, rc::Rc};

const WATCH: &str = r#"
(() => {
    let edited = false;
    const report = () => window.webkit.messageHandlers.mellowEdited.postMessage(1);
    const mark = event => {
        if (edited || !event.isTrusted) return;
        edited = true;
        report();
    };
    for (const kind of ["beforeinput", "input", "change"]) {
        window.addEventListener(kind, mark, true);
    }
    // A restored document keeps its fields, but its commit clears the draft
    // mark. WebKit sends that commit before pageshow, so report it again.
    window.addEventListener("pageshow", e => {
        if (edited && e.isTrusted && e.persisted) report();
    }, true);
})();
"#;

define_class!(
    // SAFETY: A private main-thread NSObject, retained by its content
    // controller. The endpoint owns only a bounded Rust message queue.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Endpoint]
    #[name = "MellowTabEditObserver"]
    struct Handler;
    unsafe impl NSObjectProtocol for Handler {}
    // SAFETY: Matches WKScriptMessageHandler. Never read or log the body.
    unsafe impl WKScriptMessageHandler for Handler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn edited(&self, _controller: &WKUserContentController, _message: &WKScriptMessage) {
            self.ivars().event(WebEvent::Edited);
        }
    }
);

pub(super) struct Tab {
    endpoint: Endpoint,
    changes: RefCell<Changes>,
}

impl Tab {
    pub(super) fn commit(&self, view: &WKWebView, site: &Site) -> bool {
        // SAFETY: The delegate supplies its own main-thread view.
        let Some(url) = unsafe { view.URL() }
            .as_deref()
            .and_then(address)
            .filter(|s| site.contains(s))
        else {
            return false;
        };
        self.changes.borrow_mut().committed(&self.endpoint, url);
        true
    }

    pub(super) fn has_document(&self) -> bool {
        self.changes.borrow().has_document()
    }
}

impl Network {
    pub(in crate::page) fn prepare_tab(
        config: &WKWebViewConfiguration,
        first: &str,
        mtm: MainThreadMarker,
        endpoint: Endpoint,
        rules: Rc<SpaceRules>,
    ) -> Option<Self> {
        let site = Site::tab(first)?;
        let this = Handler::alloc(mtm).set_ivars(endpoint.clone());
        // SAFETY: Set up a fresh per-view controller before any load. The
        // script and its only handler live in the same private content world.
        let script = unsafe {
            let handler: Retained<Handler> = msg_send![super(this), init];
            let world =
                WKContentWorld::worldWithName(&NSString::from_str("app.mellownext.edits"), mtm);
            let name = NSString::from_str("mellowEdited");
            let content = config.userContentController();
            content.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*handler),
                &world,
                &name,
            );
            config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
            script(WATCH, &world, mtm)
        };
        let reports = endpoint.clone();
        let blocking = Blocking {
            rules,
            scripts: vec![script],
            port: Some(Box::new(move |event| reports.event(event))),
        };
        let tab = Tab {
            endpoint,
            changes: RefCell::default(),
        };
        Self::configure(config, first, mtm, site, blocking, Some(tab))
    }

    pub(in crate::page) fn observe(&self, view: &WKWebView) -> Result<(), ()> {
        let state = self.delegate.ivars();
        let tab = state.tab.as_ref().ok_or(())?;
        // SAFETY: Only use the main thread’s current view. An uncommitted
        // request, a superseded delegate or a pending load has no title.
        let progress = unsafe { (view.isLoading(), view.canGoBack(), view.canGoForward()) };
        let stable = if self.ready() && !progress.0 {
            let url = self.committed(view).ok_or(())?;
            if !tab.has_document() {
                return Err(());
            }
            let title = unsafe { view.title() }
                .filter(|s| s.length() <= 1024)
                .map(|s| s.to_string());
            Some((url, title))
        } else {
            None
        };
        tab.changes
            .borrow_mut()
            .observe(&tab.endpoint, stable, progress);
        if self.refused() {
            tab.endpoint.event(WebEvent::Refused);
        }
        Ok(())
    }
}
