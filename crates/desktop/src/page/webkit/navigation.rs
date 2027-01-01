//! A network delegate is owned by a single view. It has no reference
//! to a session, clipboard, file chooser, or desktop window.
#[cfg(feature = "mac-webkit-tabs")]
mod forms;
#[cfg(feature = "mac-webkit-tabs")]
mod observer;
use super::{
    filtering::{Filtering, Report, Script},
    policy::Site,
    rules::SpaceRules,
};
use block2::DynBlock;
use objc2::{
    DefinedClass, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSError, NSHTTPURLResponse, NSObject, NSObjectProtocol, NSString,
    NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKFrameInfo, WKMediaCaptureType, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy, WKNavigationType,
    WKOpenPanelParameters, WKPermissionDecision, WKSecurityOrigin, WKUIDelegate, WKWebView,
    WKWebViewConfiguration, WKWindowFeatures,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(in crate::page) fn address(url: &NSURL) -> Option<String> {
    let raw = url.absoluteString()?;
    (raw.length() <= mellow_address::MAX_ADDRESS).then(|| raw.to_string())
}

struct State {
    site: Site,
    filtering: Rc<Filtering>,
    #[cfg(feature = "mac-webkit-tabs")]
    tab: Option<observer::Tab>,
    #[cfg(feature = "mac-webkit-tabs")]
    forms: forms::Forms,
    active: RefCell<Option<Retained<WKNavigation>>>,
    stamp: Cell<u64>,
    finished: Cell<bool>,
    refused: Cell<bool>,
    failed: Cell<bool>,
    closed: Cell<bool>,
}

impl State {
    fn refuse(&self) {
        self.refused.set(true);
    }

    fn current(&self, navigation: Option<&WKNavigation>) -> bool {
        self.active
            .borrow()
            .as_deref()
            .zip(navigation)
            .is_some_and(|(a, b)| std::ptr::eq(a, b))
    }

    fn allowed(&self, action: &WKNavigationAction) -> bool {
        if self.closed.get() || self.failed.get() {
            return false;
        }
        // SAFETY: All delegate arguments are borrowed on the main thread.
        // No target frame means the request is for another window.
        unsafe {
            if action.targetFrame().is_none() {
                return false;
            }
            let request = action.request();
            let Some(url) = request.URL().as_deref().and_then(address) else {
                return false;
            };
            let method = request.HTTPMethod().map(|m| m.to_string());
            self.site.request(
                &url,
                method.as_deref(),
                request.HTTPBody().is_some() || request.HTTPBodyStream().is_some(),
                action.shouldPerformDownload()
                    || matches!(
                        action.navigationType(),
                        WKNavigationType::FormSubmitted | WKNavigationType::FormResubmitted
                    ),
            )
        }
    }

    fn renderable(&self, decision: &WKNavigationResponse) -> bool {
        if self.closed.get() || self.failed.get() {
            return false;
        }
        // SAFETY: Only inspect the live response in its policy callback.
        let response = unsafe {
            if !decision.canShowMIMEType() {
                return false;
            }
            decision.response()
        };
        let Some(http) = response.downcast_ref::<NSHTTPURLResponse>() else {
            return false;
        };
        let Some(url) = response.URL().as_deref().and_then(address) else {
            return false;
        };
        let Some(mime) = response.MIMEType() else {
            return false;
        };
        let disposition = http
            .valueForHTTPHeaderField(&NSString::from_str("Content-Disposition"))
            .map(|s| s.to_string());
        self.site
            .response(&url, &mime.to_string(), disposition.as_deref())
    }

    /// A malicious page that the main frame is about to ask for.
    fn stops(&self, action: &WKNavigationAction) -> bool {
        // SAFETY: Only inspect the live action in its policy callback.
        unsafe {
            action
                .targetFrame()
                .is_some_and(|frame| frame.isMainFrame())
                && action
                    .request()
                    .URL()
                    .as_deref()
                    .and_then(address)
                    .is_some_and(|url| self.filtering.stops(&url))
        }
    }

    /// The last moment before the new document. Its rules go in first.
    fn prepares(&self, decision: &WKNavigationResponse) -> bool {
        // SAFETY: As above.
        let (main, url) = unsafe { (decision.isForMainFrame(), decision.response().URL()) };
        let Some(url) = url.as_deref().and_then(address) else {
            return false;
        };
        if main {
            return self.filtering.document(&url);
        }
        self.filtering.frame(&url);
        true
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements. State is private to
    // this main-thread delegate. WebKit holds its delegates weakly.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    #[name = "MellowComparisonDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: These signatures match the public WKNavigationDelegate
    // methods. Each synchronous decision block is called exactly once.
    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _view: &WKWebView,
            action: &WKNavigationAction,
            reply: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let state = self.ivars();
            let policy = if !state.allowed(action) {
                state.refuse();
                WKNavigationActionPolicy::Cancel
            } else if state.stops(action) {
                // The view reported this itself.
                WKNavigationActionPolicy::Cancel
            } else {
                WKNavigationActionPolicy::Allow
            };
            reply.call((policy,));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn response(
            &self,
            _view: &WKWebView,
            response: &WKNavigationResponse,
            reply: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let state = self.ivars();
            let policy = if !state.renderable(response) {
                state.refuse();
                WKNavigationResponsePolicy::Cancel
            } else if state.prepares(response) {
                WKNavigationResponsePolicy::Allow
            } else {
                WKNavigationResponsePolicy::Cancel
            };
            reply.call((policy,));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn began(&self, _view: &WKWebView, navigation: Option<&WKNavigation>) {
            let state = self.ivars();
            #[cfg(feature = "mac-webkit-tabs")]
            state.forms.invalidate();
            state.finished.set(false);
            state.stamp.set(state.stamp.get().wrapping_add(1));
            if let Some(slot) = navigation {
                state.active.replace(Some(slot.retain()));
            } else {
                state.failed.set(true);
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, view: &WKWebView, navigation: Option<&WKNavigation>) {
            let state = self.ivars();
            if !state.current(navigation) || state.closed.get() || state.failed.get() {
                return;
            }
            #[cfg(feature = "mac-webkit-tabs")]
            if let Some(tab) = &state.tab
                && !tab.commit(view, &state.site)
            {
                state.failed.set(true);
                return;
            }
            // SAFETY: The delegate supplies its own main-thread view.
            if let Some(url) = unsafe { view.URL() }.as_deref().and_then(address) {
                #[cfg(feature = "mac-webkit-tabs")]
                state.forms.commit(state.stamp.get(), &url);
                state.filtering.committed(&url);
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _view: &WKWebView, navigation: Option<&WKNavigation>) {
            let state = self.ivars();
            if state.current(navigation) {
                state.finished.set(true);
                state.active.take();
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn stopped(&self, _view: &WKWebView, navigation: Option<&WKNavigation>, _reason: &NSError) {
            let state = self.ivars();
            if state.current(navigation) {
                // A failed provisional request has not replaced the page.
                // Keep its draft, back stack and address.
                #[cfg(feature = "mac-webkit-tabs")]
                if let Some(tab) = &state.tab
                    && tab.has_document()
                {
                    state.active.take();
                    state.finished.set(true);
                    if !state.filtering.stopped() {
                        state.refuse();
                    }
                    return;
                }
                // A first page can redirect to a malicious one. This view
                // stays empty and can still open it after a confirmation.
                if state.filtering.stopped() {
                    state.active.take();
                    return;
                }
                state.failed.set(true);
            }
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed(&self, _view: &WKWebView, navigation: Option<&WKNavigation>, _reason: &NSError) {
            if self.ivars().current(navigation) {
                self.ivars().failed.set(true);
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn terminated(&self, _view: &WKWebView) {
            #[cfg(feature = "mac-webkit-tabs")]
            self.ivars().forms.invalidate();
            self.ivars().failed.set(true);
        }
    }

    // SAFETY: WKUIDelegate methods run on the application thread. Refuse
    // each request without dereferencing any page-supplied strings or
    // returning a native object. Finish every block before returning.
    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn popup(
            &self,
            _view: &WKWebView,
            _config: &WKWebViewConfiguration,
            _action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            self.ivars().refuse();
            None
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn picker(
            &self,
            _view: &WKWebView,
            _options: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            reply: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            self.ivars().refuse();
            reply.call((std::ptr::null_mut(),));
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn capture(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            _kind: WKMediaCaptureType,
            reply: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            self.ivars().refuse();
            reply.call((WKPermissionDecision::Deny,));
        }

        #[unsafe(method(webView:requestDeviceOrientationAndMotionPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn sensors(
            &self,
            _view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            reply: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            self.ivars().refuse();
            reply.call((WKPermissionDecision::Deny,));
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(
            &self,
            _view: &WKWebView,
            _message: &NSString,
            _frame: &WKFrameInfo,
            reply: &DynBlock<dyn Fn()>,
        ) {
            self.ivars().refuse();
            reply.call(());
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(
            &self,
            _view: &WKWebView,
            _message: &NSString,
            _frame: &WKFrameInfo,
            reply: &DynBlock<dyn Fn(Bool)>,
        ) {
            self.ivars().refuse();
            reply.call((Bool::NO,));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(
            &self,
            _view: &WKWebView,
            _prompt: &NSString,
            _text: Option<&NSString>,
            _frame: &WKFrameInfo,
            reply: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            self.ivars().refuse();
            reply.call((std::ptr::null_mut(),));
        }
    }
);

/// What a view blocks with, and the fixed scripts that it keeps.
struct Blocking {
    rules: Rc<SpaceRules>,
    scripts: Vec<Script>,
    port: Option<Report>,
}

pub(in crate::page) struct Network {
    delegate: Retained<Delegate>,
    #[cfg(feature = "mac-webkit-tabs")]
    content: Retained<objc2_web_kit::WKUserContentController>,
    filtering: Rc<Filtering>,
    pending: Option<Retained<NSURLRequest>>,
}

impl Network {
    pub(in crate::page) fn prepare(
        config: &WKWebViewConfiguration,
        first: &str,
        mtm: MainThreadMarker,
    ) -> Option<Self> {
        Self::configure(
            config,
            first,
            mtm,
            Site::from_url(first)?,
            Blocking {
                rules: SpaceRules::for_comparison(),
                scripts: Vec::new(),
                port: None,
            },
            #[cfg(feature = "mac-webkit-tabs")]
            None,
        )
    }

    fn configure(
        config: &WKWebViewConfiguration,
        first: &str,
        mtm: MainThreadMarker,
        site: Site,
        blocking: Blocking,
        #[cfg(feature = "mac-webkit-tabs")] tab: Option<observer::Tab>,
    ) -> Option<Self> {
        let url = NSURL::URLWithString(&NSString::from_str(first))?;
        if address(&url)?.as_str() != first {
            return None;
        }
        let request = NSURLRequest::requestWithURL(&url);
        // SAFETY: The controller of a fresh, per-view configuration.
        let content = unsafe { config.userContentController() };
        let filtering = Filtering::install(
            blocking.rules,
            &content,
            blocking.scripts,
            blocking.port,
            mtm,
        );
        let state = State {
            site,
            filtering: filtering.clone(),
            #[cfg(feature = "mac-webkit-tabs")]
            tab,
            #[cfg(feature = "mac-webkit-tabs")]
            forms: forms::Forms::default(),
            active: RefCell::default(),
            stamp: Cell::new(0),
            finished: Cell::new(false),
            refused: Cell::new(false),
            failed: Cell::new(false),
            closed: Cell::new(false),
        };
        let this = Delegate::alloc(mtm).set_ivars(state);
        // SAFETY: Initialize the new delegate and configure the main-thread
        // view before constructing it. These preferences belong only to it.
        let delegate = unsafe { msg_send![super(this), init] };
        unsafe {
            let preferences = config.preferences();
            preferences.setJavaScriptCanOpenWindowsAutomatically(false);
            preferences.setElementFullscreenEnabled(false);
            config.setAllowsAirPlayForMediaPlayback(false);
        }
        Some(Self {
            delegate,
            #[cfg(feature = "mac-webkit-tabs")]
            content,
            filtering,
            pending: Some(request),
        })
    }

    pub(in crate::page) fn bind(&self, view: &WKWebView) {
        #[cfg(feature = "mac-webkit-tabs")]
        self.bind_forms(view);
        // SAFETY: Self retains both weak delegates until the view is retired.
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*self.delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*self.delegate)));
            view.setAllowsLinkPreview(false);
            view.setAllMediaPlaybackSuspended_completionHandler(true, None);
        }
    }

    pub(in crate::page) fn advance(&mut self, view: &WKWebView) -> Result<(), ()> {
        let state = self.delegate.ivars();
        if state.failed.get() || state.closed.get() {
            return Err(());
        }
        self.filtering.rules().poll(view.mtm());
        if let Some(request) = &self.pending {
            if self.rules_failed() {
                return Err(());
            }
            if self.filtering.ready() {
                // SAFETY: The original controller is shared with the copy
                // of our configuration that WebKit installed in this view.
                unsafe { view.loadRequest(request) }.ok_or(())?;
                self.pending = None;
            }
        }
        self.filtering.report();
        Ok(())
    }

    pub(in crate::page) fn load(&self, view: &WKWebView, address_str: &str) -> Option<()> {
        let state = self.delegate.ivars();
        if self.preparing_filters()
            || state.failed.get()
            || state.closed.get()
            || !state.site.contains(address_str)
        {
            return None;
        }
        let url = NSURL::URLWithString(&NSString::from_str(address_str))?;
        if address(&url)? != address_str {
            return None;
        }
        // SAFETY: A validated web GET on this delegate’s main-thread view.
        unsafe {
            view.loadRequest(&NSURLRequest::requestWithURL(&url))?;
        }
        Some(())
    }

    /// No page was opened, because there are no usable rules.
    pub(in crate::page) fn rules_failed(&self) -> bool {
        self.pending.is_some() && self.filtering.rules().broken()
    }

    /// Open the page that was just stopped, this once.
    #[cfg(feature = "mac-webkit-tabs")]
    pub(in crate::page) fn open_stopped(&self, view: &WKWebView, address: &str) -> Option<()> {
        if !self.filtering.confirm(address) {
            return None;
        }
        self.load(view, address)
    }

    pub(in crate::page) fn preparing_filters(&self) -> bool {
        self.pending.is_some()
    }

    pub(in crate::page) fn ready(&self) -> bool {
        self.delegate.ivars().finished.get()
    }

    pub(in crate::page) fn stamp(&self) -> u64 {
        self.delegate.ivars().stamp.get()
    }

    pub(in crate::page) fn refused(&self) -> bool {
        self.delegate.ivars().refused.replace(false)
    }

    pub(in crate::page) fn committed(&self, view: &WKWebView) -> Option<String> {
        let state = self.delegate.ivars();
        if !self.ready() || state.closed.get() || state.failed.get() {
            return None;
        }
        // SAFETY: Read the active address from our main-thread view.
        let url = unsafe { view.URL() }.as_deref().and_then(address)?;
        state.site.contains(&url).then_some(url)
    }

    pub(in crate::page) fn close(&self) {
        #[cfg(feature = "mac-webkit-tabs")]
        self.delegate.ivars().forms.invalidate();
        self.delegate.ivars().closed.set(true);
        #[cfg(feature = "mac-webkit-tabs")]
        if self.delegate.ivars().tab.is_some() {
            // SAFETY: Each tab owns its own content controller.
            unsafe {
                self.content.removeAllScriptMessageHandlers();
                self.content.removeAllUserScripts();
            }
        }
    }
}
