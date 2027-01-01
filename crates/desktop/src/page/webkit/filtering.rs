//! What one native view blocks. The decision about the main response knows
//! the final address, and nothing of the new document has run yet. WebKit
//! applies changes to lists and scripts before it sees the answer.
use super::rules::{Set, SpaceRules};
use block2::DynBlock;
use mellow_blocking::{Document, Kind, Policy, Query, Verdict, page_scripts};
use mellow_host::WebEvent;
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::{Retained, Weak as WeakObject},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSString};
use objc2_web_kit::{
    WKContentWorld, WKScriptMessage, WKScriptMessageHandlerWithReply, WKUserContentController,
    WKUserScript, WKUserScriptInjectionTime,
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::{Rc, Weak},
    sync::Arc,
};

/// The same scripts as in the WebKitGTK helper.
const NAMES: &str = include_str!("../../../../../helpers/webkit/src/names.js");
const FRAME: &str = include_str!("../../../../../helpers/webkit/src/frame.js");
const WORLD: &str = "app.mellownext.blocking";
const MAX_FRAMES: usize = 128;
/// A batch has at most 500 classes and 500 ids of 256 characters.
const MAX_MESSAGE: usize = 1024 * 1024;

pub(super) type Script = Retained<WKUserScript>;
/// Only a tab has a shell that wants to know.
pub(super) type Report = Box<dyn Fn(WebEvent)>;

#[derive(Default)]
struct State {
    attached: Vec<Set>,
    policy: Option<Arc<Policy>>,
    top: String,
    frames: BTreeMap<String, Document>,
    stopped: Option<String>,
    confirmed: Option<String>,
    reported: u64,
}

pub(super) struct Filtering {
    rules: Rc<SpaceRules>,
    /// WebKit retains the controller for the view. It retains the handler
    /// below, which only has a weak reference to this value.
    content: WeakObject<WKUserContentController>,
    mtm: MainThreadMarker,
    port: Option<Report>,
    /// WebKit can only remove every script. These come back each time.
    fixed: Vec<Script>,
    state: RefCell<State>,
}

define_class!(
    // SAFETY: A private main-thread NSObject, retained by its content
    // controller. It owns no view and no page data.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Weak<Filtering>]
    #[name = "MellowSelectorHandler"]
    struct Handler;
    unsafe impl NSObjectProtocol for Handler {}
    // SAFETY: Matches the protocol. The reply block is called exactly once.
    unsafe impl WKScriptMessageHandlerWithReply for Handler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
        fn names(
            &self,
            _controller: &WKUserContentController,
            message: &WKScriptMessage,
            reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>,
        ) {
            // SAFETY: Read the body only inside this main-thread callback.
            let body = unsafe { message.body() };
            let css = body
                .downcast_ref::<NSString>()
                .filter(|text| text.length() <= MAX_MESSAGE)
                .zip(self.ivars().upgrade())
                .and_then(|(text, filtering)| filtering.generic(&text.to_string()));
            let answer = css.map(|css| NSString::from_str(&css));
            let value = answer
                .as_deref()
                .map_or(std::ptr::null_mut(), |text| {
                    std::ptr::from_ref::<NSString>(text).cast::<AnyObject>().cast_mut()
                });
            reply.call((value, std::ptr::null_mut()));
        }
    }
);

pub(super) fn script(code: &str, world: &WKContentWorld, mtm: MainThreadMarker) -> Script {
    // SAFETY: WebKit copies the source of this new script.
    unsafe {
        WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(mtm),
            &NSString::from_str(code),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
            world,
        )
    }
}

fn plain(url: &str) -> &str {
    url.split('#').next().unwrap_or_default()
}

impl Filtering {
    pub(super) fn install(
        rules: Rc<SpaceRules>,
        content: &Retained<WKUserContentController>,
        mut fixed: Vec<Script>,
        port: Option<Report>,
        mtm: MainThreadMarker,
    ) -> Rc<Self> {
        // SAFETY: The app's own world, apart from the page's scripts.
        let world = unsafe { WKContentWorld::worldWithName(&NSString::from_str(WORLD), mtm) };
        fixed.push(script(&format!("{NAMES}({FRAME});"), &world, mtm));
        let this = Rc::new(Self {
            rules,
            content: WeakObject::from_retained(content),
            mtm,
            port,
            fixed,
            state: RefCell::default(),
        });
        let handler = Handler::alloc(mtm).set_ivars(Rc::downgrade(&this));
        // SAFETY: A new handler and a fresh controller on the main thread.
        unsafe {
            let handler: Retained<Handler> = msg_send![super(handler), init];
            content.addScriptMessageHandlerWithReply_contentWorld_name(
                ProtocolObject::from_ref(&*handler),
                &world,
                &NSString::from_str("names"),
            );
            for script in &this.fixed {
                content.addUserScript(script);
            }
        }
        this
    }

    pub(super) fn rules(&self) -> &Rc<SpaceRules> {
        &self.rules
    }

    fn event(&self, event: WebEvent) {
        if let Some(port) = &self.port {
            port(event);
        }
    }

    /// Tell the shell once which settings are in use here.
    pub(super) fn report(&self) {
        let applied = self.rules.applied();
        let mut state = self.state.borrow_mut();
        if applied > state.reported {
            state.reported = applied;
            self.event(WebEvent::RulesApplied(applied));
        }
    }

    /// The lists are in place before the view gets its first address.
    pub(super) fn ready(&self) -> bool {
        if self.rules.current().is_none() {
            return false;
        }
        self.attach(true);
        true
    }

    fn attach(&self, active: bool) {
        let Some(content) = self.content.load() else {
            return;
        };
        let rules = self.rules.current().filter(|_| active);
        let wanted: Vec<Set> = rules
            .map(|rules| rules.lists().map(Clone::clone).into())
            .unwrap_or_default();
        let mut state = self.state.borrow_mut();
        if wanted.len() == state.attached.len()
            && wanted
                .iter()
                .zip(&state.attached)
                .all(|(a, b)| Rc::ptr_eq(a, b))
        {
            return;
        }
        // SAFETY: This controller belongs to one view on this thread.
        unsafe {
            content.removeAllContentRuleLists();
            for list in wanted.iter().flat_map(|set| set.iter()) {
                content.addContentRuleList(list);
            }
        }
        state.attached = wanted;
    }

    fn policy(&self) -> Option<Arc<Policy>> {
        Some(self.rules.current()?.policy)
    }

    /// The main frame wants this address. True means that it must not get
    /// it. Apple's WebKit asks before it sends a request or a redirect.
    pub(super) fn stops(&self, url: &str) -> bool {
        let Some(policy) = self.policy() else {
            return true;
        };
        let mut state = self.state.borrow_mut();
        if state.confirmed.as_deref() == Some(url) {
            return false;
        }
        let stop = matches!(
            policy.check(&Query {
                url,
                source: "",
                top: url,
                kind: Kind::Document,
                method: "GET",
            }),
            Verdict::Stop
        );
        state.confirmed = None;
        if stop {
            let repeated = state.stopped.replace(url.to_owned()).as_deref() == Some(url);
            drop(state);
            if !repeated {
                self.event(WebEvent::Stopped { url: url.into() });
            }
        } else {
            state.stopped = None;
        }
        stop
    }

    /// Whether the last navigation ended because of a malicious page.
    pub(super) fn stopped(&self) -> bool {
        self.state.borrow().stopped.is_some()
    }

    #[cfg(feature = "mac-webkit-tabs")]
    pub(super) fn confirm(&self, url: &str) -> bool {
        let mut state = self.state.borrow_mut();
        if state.stopped.as_deref() != Some(url) {
            return false;
        }
        state.confirmed = state.stopped.take();
        true
    }

    /// The main response. Prepare for the document that replaces this one.
    pub(super) fn document(&self, url: &str) -> bool {
        if self.stops(url) {
            return false;
        }
        let Some(policy) = self.policy() else {
            return false;
        };
        let active = policy.active(url);
        self.attach(active);
        {
            let mut state = self.state.borrow_mut();
            state.frames.clear();
            state.policy = active.then_some(policy);
            state.top = url.to_owned();
        }
        if let Some(content) = self.content.load() {
            // SAFETY: As in `attach`. Scripts of the page that is still
            // shown have run already.
            unsafe {
                content.removeAllUserScripts();
                for script in &self.fixed {
                    content.addUserScript(script);
                }
            }
        }
        self.frame(url);
        true
    }

    /// The response for any document in this page.
    pub(super) fn frame(&self, url: &str) {
        let mut state = self.state.borrow_mut();
        let key = plain(url);
        if state.frames.len() >= MAX_FRAMES || state.frames.contains_key(key) {
            return;
        }
        let (Some(policy), Some(content)) = (state.policy.clone(), self.content.load()) else {
            return;
        };
        let document = policy.document(url, &state.top);
        let code = page_scripts(url, &document);
        // SAFETY: Two fixed worlds, and new scripts for this controller.
        unsafe {
            let page = WKContentWorld::pageWorld(self.mtm);
            let own = WKContentWorld::worldWithName(&NSString::from_str(WORLD), self.mtm);
            for (code, world) in [(code.main, page), (code.isolated, own)] {
                if !code.is_empty() {
                    let code = format!("(location => {{\n{code}\n}})({FRAME});");
                    content.addUserScript(&script(&code, &world, self.mtm));
                }
            }
        }
        state.frames.insert(key.to_owned(), document);
    }

    /// The page cache restores a document without a response. Its scripts
    /// are still in place. Only the lists depend on the address.
    pub(super) fn committed(&self, url: &str) {
        let same = plain(&self.state.borrow().top) == plain(url);
        if !same {
            let policy = self.policy().filter(|policy| policy.active(url));
            self.attach(policy.is_some());
            let mut state = self.state.borrow_mut();
            state.top = url.to_owned();
            state.policy = policy;
        }
        let enabled = {
            let mut state = self.state.borrow_mut();
            state.confirmed = None;
            state.stopped = None;
            state.policy.is_some()
        };
        // WebKit tells nobody what it blocked.
        self.event(WebEvent::Filtering {
            enabled,
            blocked: 0,
            recent: Vec::new(),
        });
    }

    /// None ends the questions of this frame.
    fn generic(&self, message: &str) -> Option<String> {
        let message: serde_json::Value = serde_json::from_str(message).ok()?;
        let list = |name: &str| -> Option<Vec<&str>> {
            let names = message[name].as_array().filter(|list| list.len() <= 500)?;
            names.iter().map(|name| name.as_str()).collect()
        };
        let (classes, ids) = (list("classes")?, list("ids")?);
        let state = self.state.borrow();
        let document = state.frames.get(message["url"].as_str()?)?;
        if !document.generic {
            return None;
        }
        let selectors = state.policy.as_ref()?.selectors(document, &classes, &ids);
        Some(
            selectors
                .iter()
                .map(|selector| format!("{selector}{{display:none!important}}\n"))
                .collect(),
        )
    }
}
