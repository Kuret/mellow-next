//! WKWebView keeps the main frame and its private content world together.
//! The only script message is a one-time sender check. Reports, offers,
//! write results and a confirmed login return through native completion blocks.
use super::super::sign_in::{Call, MAX_REPORT, Proof, Session, WORLD};
use super::{Delegate, Network, State, address};
use block2::{DynBlock, RcBlock};
use mellow_surface::forms::{Command, Event};
use objc2::{
    DefinedClass, MainThreadOnly, define_class,
    encode::{Encoding, RefEncode},
    msg_send,
    rc::{Retained, Weak},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::NSView;
use objc2_foundation::{NSDictionary, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKFullscreenState, WKScriptMessage,
    WKScriptMessageHandlerWithReply, WKUserContentController, WKWebView,
};
use std::cell::{OnceCell, RefCell};

// The optional Security bindings are not linked by the tab adapter. Match
// the opaque SecTrustRef ABI without taking ownership or inspecting it.
enum SecTrust {}
// SAFETY: This is the Core Foundation encoding of a pointer to __SecTrust.
unsafe impl RefEncode for SecTrust {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__SecTrust", &[]));
}

#[derive(Default)]
pub(super) struct Forms {
    view: OnceCell<Weak<WKWebView>>,
    committed: RefCell<Option<Proof>>,
    frame: RefCell<Option<Retained<WKFrameInfo>>>,
    /// The address the watched document had when the session last heard of it.
    address: RefCell<Option<String>>,
    session: RefCell<Session>,
}

impl Forms {
    pub(super) fn invalidate(&self) {
        self.committed.take();
        self.frame.take();
        self.session.borrow_mut().stop();
    }
    pub(super) fn commit(&self, stamp: u64, url: &str) {
        self.committed.replace(Proof::new(stamp, url));
    }
}

fn world(view: &WKWebView) -> Retained<WKContentWorld> {
    // SAFETY: Use a named, non-page content world on the main thread.
    unsafe { WKContentWorld::worldWithName(&NSString::from_str(WORLD), view.mtm()) }
}

impl State {
    fn proof(&self, view: &WKWebView) -> Option<Proof> {
        if self.closed.get()
            || self.failed.get()
            || !self.finished.get()
            || !std::ptr::eq(view, &*self.forms.view.get()?.load()?)
            || view.isHiddenOrHasHiddenAncestor()
        {
            return None;
        }
        let window = view.window()?;
        let responder = window.firstResponder()?;
        let responder: &AnyObject = &responder;
        if !window.isKeyWindow() || !responder.downcast_ref::<NSView>()?.isDescendantOf(view) {
            return None;
        }
        // SAFETY: Only inspect the currently bound view on AppKit's thread.
        // serverTrust returns a borrowed SecTrustRef. The delegate uses
        // WebKit's default trust evaluation and never overrides errors.
        let url = unsafe {
            let trust: *const SecTrust = msg_send![view, serverTrust];
            if trust.is_null()
                || view.isLoading()
                || view.isInspectable()
                || !view.hasOnlySecureContent()
                || view.fullscreenState() != WKFullscreenState::NotInFullscreen
            {
                return None;
            }
            view.URL().as_deref().and_then(address)?
        };
        let proof = Proof::new(self.stamp.get(), &url)?;
        (self.forms.committed.borrow().as_ref() == Some(&proof)).then_some(proof)
    }

    fn authenticate(&self, message: &WKScriptMessage) -> Option<()> {
        // SAFETY: Inspect only WebKit's sender information. No page-supplied
        // URL, role, field ID or authorization travels through this handler.
        unsafe {
            let view = message.webView()?;
            let proof = self.proof(&view)?;
            let frame = message.frameInfo();
            if message.world() != world(&view)
                || !frame.isMainFrame()
                || !std::ptr::eq(&*frame.webView()?, &*view)
                || self.forms.frame.borrow().is_some()
            {
                return None;
            }
            let body = message.body();
            let id = body.downcast_ref::<NSString>()?;
            if id.length() > 20
                || !self
                    .forms
                    .session
                    .borrow()
                    .expects_frame(&id.to_string(), &proof)
            {
                return None;
            }
            let url = mellow_address::parse_web(&view.URL().as_deref().and_then(address)?)?;
            let origin = frame.securityOrigin();
            let port = match origin.port() {
                0 => 443,
                p => u16::try_from(p).ok()?,
            };
            if origin.protocol().to_string() != "https"
                || origin.host().to_string() != url.host_str()?
                || port != url.port_or_known_default()?
            {
                return None;
            }
            self.forms.frame.replace(Some(frame));
        }
        Some(())
    }
}

define_class!(
    // SAFETY: A main-thread handler holding only a weak navigation delegate.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Weak<Delegate>]
    #[name = "MellowSignInFrame"]
    struct Handler;
    unsafe impl NSObjectProtocol for Handler {}
    // SAFETY: The method follows the protocol and calls its reply exactly once.
    unsafe impl WKScriptMessageHandlerWithReply for Handler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
        fn verify(
            &self,
            _controller: &WKUserContentController,
            message: &WKScriptMessage,
            reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>,
        ) {
            let ok = self.ivars().load()
                .and_then(|delegate| delegate.ivars().authenticate(message))
                .is_some();
            let answer = NSString::from_str(if ok { "OK" } else { "Denied" });
            reply.call((std::ptr::from_ref(&*answer).cast_mut().cast(), std::ptr::null_mut()));
        }
    }
);

impl Network {
    pub(super) fn bind_forms(&self, view: &WKWebView) {
        let forms = &self.delegate.ivars().forms;
        if forms.view.set(Weak::new(view)).is_err() {
            return;
        }
        let this = Handler::alloc(view.mtm()).set_ivars(Weak::from_retained(&self.delegate));
        // SAFETY: The view's controller retains this private world handler.
        unsafe {
            let handler: Retained<Handler> = msg_send![super(this), init];
            self.content
                .addScriptMessageHandlerWithReply_contentWorld_name(
                    ProtocolObject::from_ref(&*handler),
                    &world(view),
                    &NSString::from_str("mellowSignIn"),
                );
        }
    }

    pub(in crate::page) fn forms(&self, view: &WKWebView, command: Command, visible: bool) -> bool {
        if !command.valid() {
            return false;
        }
        let state = self.delegate.ivars();
        let watch = matches!(command, Command::Watch { .. });
        let cancel = matches!(
            command,
            Command::Drop { .. }
                | Command::Watch {
                    forms: false,
                    submits: false,
                    ..
                }
        );
        let proof = if visible { state.proof(view) } else { None };
        if !cancel && (proof.is_none() || (!watch && state.forms.frame.borrow().is_none())) {
            self.stop_forms(view);
            return false;
        }
        if watch {
            state.forms.frame.take();
            // SAFETY: Read the address of our own view on the main thread.
            let url = unsafe { view.URL() }.as_deref().and_then(address);
            state.forms.address.replace(url);
        }
        let call = state.forms.session.borrow_mut().command(command, proof);
        let accepted = cancel || call.is_some();
        if let Some(call) = call {
            self.delegate.dispatch(view, call);
        }
        accepted
    }

    pub(in crate::page) fn stop_forms(&self, view: &WKWebView) {
        let forms = &self.delegate.ivars().forms;
        let stop = forms.session.borrow_mut().stop();
        if let Some(call) = stop {
            self.delegate.dispatch(view, call);
        }
        forms.frame.take();
    }

    pub(in crate::page) fn check_forms(&self, view: &WKWebView) {
        let state = self.delegate.ivars();
        if state.forms.frame.borrow().is_none() {
            return;
        }
        let Some(proof) = state.proof(view) else {
            return self.stop_forms(view);
        };
        // A new address under the same commit is a change inside the watched
        // document. Its forms are described again for the new address.
        // SAFETY: Read the address of our own view on the main thread.
        let url = unsafe { view.URL() }.as_deref().and_then(address);
        if *state.forms.address.borrow() == url {
            return;
        }
        state.forms.address.replace(url);
        let call = state.forms.session.borrow_mut().moved(Some(proof));
        if let Some(call) = call {
            self.delegate.dispatch(view, call);
        }
    }

    pub(in crate::page) fn form_events(&self, view: &WKWebView) -> Vec<Event> {
        self.check_forms(view);
        self.delegate.ivars().forms.session.borrow_mut().drain()
    }
}

impl Delegate {
    fn dispatch(&self, view: &WKWebView, call: Call) {
        let keys: Vec<_> = call
            .arguments()
            .map(|(key, _)| NSString::from_str(key))
            .collect();
        let values: Vec<_> = call
            .arguments()
            .map(|(_, value)| NSString::from_str(value))
            .collect();
        let keys: Vec<_> = keys.iter().map(|key| &**key).collect();
        let values: Vec<&AnyObject> = values.iter().map(|v| -> &AnyObject { v }).collect();
        let arguments = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
        let owner = Weak::new(self);
        let reply = RefCell::new(Some(call.reply));
        let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            let (Some(delegate), Some(reply)) = (owner.load(), reply.take()) else {
                return;
            };
            let state = delegate.ivars();
            let Some(view) = state.forms.view.get().and_then(Weak::load) else {
                return;
            };
            // SAFETY: This optional result is borrowed only during the callback.
            let text = unsafe { value.as_ref() }
                .filter(|_| error.is_null())
                .and_then(|v| v.downcast_ref::<NSString>())
                .filter(|s| s.length() <= MAX_REPORT)
                .map(|s| zeroize::Zeroizing::new(s.to_string()));
            let next = state.forms.session.borrow_mut().complete(
                reply,
                text.as_deref().map(String::as_str),
                state.proof(&view),
            );
            if let Some(call) = next {
                delegate.dispatch(&view, call);
            }
        });
        let frame = self.ivars().forms.frame.borrow().clone();
        // SAFETY: Only NSString arguments. A nil frame starts at the main
        // frame. Subsequent requests use the authenticated WKFrameInfo.
        unsafe {
            view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(&call.body),
                Some(&arguments),
                frame.as_deref(),
                &world(view),
                Some(&done),
            );
        }
    }
}
