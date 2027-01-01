//! GPUI owns a stable NSView for the lifetime of the attachment. WebKit
//! may replace its child with a placeholder while a video is full screen.
use gpui::{App, NativeView, Window};
use objc2::{MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{NSAutoresizingMaskOptions as Resize, NSResponder, NSView};
use objc2_foundation::{NSObjectProtocol, NSRect};
use objc2_web_kit::WKWebView;
use std::ptr::NonNull;

define_class!(
    // SAFETY: An AppKit view with no additional state. Its parent and its
    // web view child both live on the main thread.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[name = "MellowWebKitPane"]
    pub(super) struct Pane;
    unsafe impl NSObjectProtocol for Pane {}
    impl Pane {
        // GPUI may ask the root view to take focus before the next layout.
        // Leave any requests from a nested editor or WebKit window alone.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }
    }
);

impl Pane {
    pub(super) fn new(view: &WKWebView) -> Retained<Self> {
        let frame: NSRect = view.frame();
        // SAFETY: AppKit's designated initializer, called once before
        // sharing this new view with WebKit or the window.
        let this = Self::alloc(view.mtm()).set_ivars(());
        let pane: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setAutoresizingMask(Resize::ViewWidthSizable | Resize::ViewHeightSizable);
        pane.addSubview(view);
        pane
    }

    pub(super) fn attach(&self, window: &mut Window, cx: &mut App) -> anyhow::Result<NativeView> {
        // SAFETY: This pane is new and unattached. Only GPUI will manage
        // its frame, visibility and superview. WebKit moves the child.
        unsafe { NativeView::new(NonNull::from(self).cast(), window, cx) }
    }

    pub(super) fn contains_view(&self, view: &WKWebView) -> bool {
        view.isDescendantOf(self) && !view.isHiddenOrHasHiddenAncestor()
    }

    pub(super) fn focus_child(&self, view: &WKWebView) {
        let Some(window) = self.window() else { return };
        let pane: &NSResponder = self;
        if window
            .firstResponder()
            .as_deref()
            .is_some_and(|target| std::ptr::eq(pane, target))
            && self.contains_view(view)
            && view.acceptsFirstResponder()
        {
            window.makeFirstResponder(Some(view));
        }
    }
}
