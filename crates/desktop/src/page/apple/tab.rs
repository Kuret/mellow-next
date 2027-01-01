//! WKWebView in a stable AppKit pane. The shell still owns navigation history,
//! sync decisions, recovery, engine switching, and site data lifetime.
mod check;
mod pane;
use super::{Partition, Storage};
use crate::page::{
    native::{Endpoint, Request},
    webkit::{self, navigation::Network},
};
use anyhow::{Context, Result, ensure};
use block2::RcBlock;
pub use check::check_webkit_tabs;
use gpui::{App, Bounds, NativeView, Pixels, Window};
use mellow_host::{Host, WebAction, WebEvent};
use mellow_model::Id;
use objc2::{MainThreadOnly, rc::Retained, runtime::AnyObject};
use objc2_app_kit::NSImage;
use objc2_foundation::{MainThreadMarker, NSError, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{
    WKContentWorld, WKFindConfiguration, WKFindResult, WKFullscreenState, WKSnapshotConfiguration,
    WKWebView, WKWebViewConfiguration,
};
use pane::Pane;
use std::{
    cell::OnceCell,
    num::NonZeroU32,
    ptr::NonNull,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

pub(in crate::page) struct Tab {
    mounted: OnceCell<(Retained<Pane>, NativeView)>,
    network: Network,
    view: Retained<WKWebView>,
    port: Endpoint,
    partition: Rc<Partition>,
    proof: Option<(u64, Arc<AtomicU8>)>,
    find_request: Option<Rc<()>>,
    muted: bool,
    hidden: bool,
}

fn size(bounds: Bounds<Pixels>) -> NSSize {
    NSSize::new(
        f64::from(f32::from(bounds.size.width).clamp(1., 16384.)),
        f64::from(f32::from(bounds.size.height).clamp(1., 16384.)),
    )
}

impl Tab {
    pub(in crate::page) fn open(
        storage: &mut Storage,
        address: &str,
        bounds: Bounds<Pixels>,
        ordinary: bool,
    ) -> Result<(Self, Box<dyn Host>)> {
        Self::open_in(storage, None, address, bounds, ordinary)
    }

    /// The tab keeps the rules of this Space for its whole life. A shared
    /// storage needs one, and refuses a Space that it doesn't know.
    pub(in crate::page) fn open_in(
        storage: &mut Storage,
        space: Option<Id>,
        address: &str,
        bounds: Bounds<Pixels>,
        ordinary: bool,
    ) -> Result<(Self, Box<dyn Host>)> {
        let rules = storage.rules(space)?;
        let mtm = MainThreadMarker::new().context("WebKit requires the main window thread.")?;
        let partition = storage.webkit(mtm)?;
        let port = Endpoint::default();
        // SAFETY: Configure the checked partition and delegates before
        // constructing this UI-thread view. Network::advance is the only
        // entry point for the initial request and waits for content rules.
        let (network, view) = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&partition.data);
            let network = Network::prepare_tab(&config, address, mtm, port.clone(), rules)
                .context("WebKit couldn’t open this address. Use HTTPS or a local test page.")?;
            // Use WebKit's own full-screen window. The shell's F11 state
            // and the independent comparison controller must not change.
            config
                .preferences()
                .setElementFullscreenEnabled(ordinary && !storage.is_restricted());
            let frame = NSRect::new(NSPoint::ZERO, size(bounds));
            let view =
                WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);
            webkit::apply_color_scheme(&view);
            let bound = view.configuration().websiteDataStore();
            ensure!(
                std::ptr::eq(&*bound, &*partition.data),
                "WebKit couldn’t use this Space’s site data."
            );
            network.bind(&view);
            (network, view)
        };
        let host = port.host(partition._lease.is_some());
        let version = WebEvent::Version(webkit::version());
        ensure!(version.valid(), "WebKit didn’t report its version.");
        port.event(version);
        Ok((
            Self {
                mounted: OnceCell::new(),
                network,
                view,
                port,
                partition,
                proof: None,
                find_request: None,
                muted: false,
                hidden: false,
            },
            host,
        ))
    }

    pub(in crate::page) fn mount(&self, w: &mut Window, cx: &mut App) -> Option<NativeView> {
        if self.mounted.get().is_none() {
            let pane = Pane::new(&self.view);
            if let Ok(view) = pane.attach(w, cx) {
                let _ = self.mounted.set((pane, view));
            } else {
                self.port
                    .fail("WebKit couldn’t display this page in the window.");
            }
        }
        self.mounted.get().map(|(_, view)| view.clone())
    }

    pub(in crate::page) fn forms(&self, command: mellow_host::forms::Command) -> bool {
        let visible = !self.hidden
            && self
                .mounted
                .get()
                .is_some_and(|(pane, _)| pane.contains_view(&self.view));
        self.network.forms(&self.view, command, visible)
    }

    pub(in crate::page) fn form_events(&self) -> Vec<mellow_host::forms::Event> {
        self.network.form_events(&self.view)
    }

    pub(in crate::page) fn painted(&self) -> bool {
        self.proof.as_ref().is_some_and(|(stamp, ack)| {
            *stamp == self.network.stamp() && ack.load(Ordering::Acquire) == 1
        })
    }

    pub(in crate::page) fn advance(&mut self, bounds: Bounds<Pixels>) {
        if self.update(bounds).is_err() {
            self.port.fail(if self.network.rules_failed() {
                "WebKit couldn’t load its blocking rules."
            } else {
                "WebKit couldn’t finish loading this page."
            });
        }
    }

    fn update(&mut self, bounds: Bounds<Pixels>) -> Result<(), ()> {
        // A switch candidate has no visible element yet. Let WebKit lay
        // out the page at the intended size before retiring the old engine.
        if self.mounted.get().is_none() && self.view.frame().size != size(bounds) {
            self.view.setFrameSize(size(bounds));
            self.proof = None;
        }
        if !self.hidden
            && let Some((pane, _)) = self.mounted.get()
        {
            pane.focus_child(&self.view);
        }
        let began = self.network.preparing_filters();
        self.network.advance(&self.view)?;
        if began && !self.network.preparing_filters() {
            self.media();
        }
        for request in self.port.drain() {
            match request {
                Request::Hidden(hidden) => self.set_hidden(hidden),
                Request::Pulse(id, document) => self.pulse(id, document),
                Request::Web(action) => self.web(action),
            }
        }
        if self.network.preparing_filters() {
            return Ok(());
        }
        self.network.observe(&self.view)?;
        self.network.check_forms(&self.view);
        if self.network.ready() {
            let stamp = self.network.stamp();
            if let Some((old, proof)) = &self.proof
                && *old == stamp
            {
                if proof.load(Ordering::Acquire) == 2 {
                    return Err(());
                }
            } else {
                self.request_proof(stamp);
            }
        }
        Ok(())
    }

    fn request_proof(&mut self, stamp: u64) {
        let ack = Arc::new(AtomicU8::new(0));
        self.proof = Some((stamp, ack.clone()));
        let answer = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            ack.store(
                if !image.is_null() && error.is_null() {
                    1
                } else {
                    2
                },
                Ordering::Release,
            );
        });
        // SAFETY: Wait for an updated render of one point. No pixels are
        // retained or displayed, and a late reply has its own generation.
        unsafe {
            let config = WKSnapshotConfiguration::new(self.view.mtm());
            config.setRect(NSRect::new(NSPoint::ZERO, NSSize::new(1., 1.)));
            config.setAfterScreenUpdates(true);
            self.view
                .takeSnapshotWithConfiguration_completionHandler(Some(&config), &answer);
        }
    }

    pub(in crate::page) fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        if hidden {
            self.network.stop_forms(&self.view);
            self.dismiss_media();
        }
        self.view.setHidden(hidden);
        self.media();
    }

    pub(in crate::page) fn leave_fullscreen(&self) {
        // SAFETY: Query only this tab's main-thread view. WebKit owns the
        // presentation window even while GPUI's window isn't active.
        let state = unsafe { self.view.fullscreenState() };
        if matches!(
            state,
            WKFullscreenState::EnteringFullscreen | WKFullscreenState::InFullscreen
        ) {
            self.dismiss_media();
        }
    }

    fn dismiss_media(&self) {
        // SAFETY: Main-thread WebKit call. Closes the page's full-screen
        // window and picture-in-picture without toggling the GPUI window.
        unsafe {
            self.view
                .closeAllMediaPresentationsWithCompletionHandler(None)
        }
    }

    fn media(&self) {
        let suspended = self.muted || self.hidden;
        // SAFETY: Suspending all playback is local to this web view.
        unsafe {
            self.view
                .setAllMediaPlaybackSuspended_completionHandler(suspended, None);
        }
    }

    fn web(&mut self, action: WebAction) {
        if matches!(
            action,
            WebAction::Back
                | WebAction::Forward
                | WebAction::Reload { .. }
                | WebAction::Load(_)
                | WebAction::OpenStopped(_)
                | WebAction::Stop
        ) {
            self.network.stop_forms(&self.view);
        }
        // SAFETY: All commands are bounded by the port and consumed on the
        // application thread. The policy delegate validates every request.
        unsafe {
            match action {
                WebAction::Back => {
                    self.view.goBack();
                }
                WebAction::Forward => {
                    self.view.goForward();
                }
                WebAction::Load(url) => {
                    if self.network.load(&self.view, &url).is_none() {
                        self.port.event(WebEvent::Refused);
                    }
                }
                WebAction::Reload { fresh: true } => {
                    self.view.reloadFromOrigin();
                }
                WebAction::Reload { fresh: false } => {
                    self.view.reload();
                }
                WebAction::ExitFullscreen => self.dismiss_media(),
                WebAction::Stop => self.view.stopLoading(),
                WebAction::Zoom(percent) => self.view.setPageZoom(f64::from(percent) / 100.),
                WebAction::Mute(muted) => {
                    self.muted = muted;
                    self.media();
                }
                WebAction::OpenStopped(url) => {
                    if self.network.open_stopped(&self.view, &url).is_none() {
                        self.port.event(WebEvent::Refused);
                    }
                }
                WebAction::Find { text, forward, .. } => self.find(&text, forward),
                _ => {}
            }
        }
    }

    fn find(&mut self, text: &str, forward: bool) {
        let port = self.port.clone();
        let request = Rc::new(());
        let current = Rc::downgrade(&request);
        self.find_request = Some(request);
        let reply = RcBlock::new(move |found: NonNull<WKFindResult>| {
            if current.upgrade().is_none() {
                return;
            }
            // SAFETY: Only read this non-null result inside the callback.
            let yes = u32::from(unsafe { found.as_ref().matchFound() });
            port.event(WebEvent::Matches {
                index: yes,
                total: yes,
            });
        });
        // SAFETY: The view copies this request and callback on the main thread.
        unsafe {
            let opts = WKFindConfiguration::new(self.view.mtm());
            opts.setWraps(true);
            opts.setBackwards(!forward);
            self.view.findString_withConfiguration_completionHandler(
                &NSString::from_str(text),
                Some(&opts),
                &reply,
            );
        }
    }

    fn pulse(&self, id: NonZeroU32, document: bool) {
        if !document {
            self.port.event(WebEvent::Pulse(id));
            return;
        }
        let port = self.port.clone();
        let done = RcBlock::new(move |_value: *mut AnyObject, error: *mut NSError| {
            if error.is_null() {
                port.event(WebEvent::Pulse(id));
            }
        });
        // SAFETY: A constant expression tests only renderer responsiveness.
        unsafe {
            let world = WKContentWorld::defaultClientWorld(self.view.mtm());
            self.view
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str("1"),
                    None,
                    &world,
                    Some(&done),
                );
        }
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.network.stop_forms(&self.view);
        self.network.close();
        // SAFETY: Silence and stop before either the weak delegate or
        // the store lease can go away. WebKit completes dismissal on the main thread.
        unsafe {
            self.view
                .setAllMediaPlaybackSuspended_completionHandler(true, None);
            self.view.setHidden(true);
            self.view.stopLoading();
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            // Keep the placeholder's parent and storage lease through
            // WebKit's asynchronous return from its presentation window.
            if self.view.fullscreenState() != WKFullscreenState::NotInFullscreen {
                let closing = (self.mounted.take(), self.partition.clone());
                let done = RcBlock::new(move || {
                    let _ = &closing;
                });
                self.view
                    .closeAllMediaPresentationsWithCompletionHandler(Some(&done));
            } else {
                self.dismiss_media();
            }
        }
    }
}
