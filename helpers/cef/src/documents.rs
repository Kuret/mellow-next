//! All CDP state and held callbacks live on CEF's UI thread. IO selects the
//! policy at request start. A registration belongs to a URL under that policy.
use super::{
    devtools::{Observing, attach_frames, call},
    *,
};
use mellow_blocking::{Document, Policy, page_scripts};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

const WORLD: &str = "MellowFilters";
const BINDING: &str = "mellowSelectors";
pub(super) const MAIN_LIMIT: Duration = Duration::from_secs(3);
const FRAME_LIMIT: Duration = Duration::from_secs(1);

thread_local! {
    static VIEWS:RefCell<BTreeMap<i32,Installer>>=RefCell::default();
}

struct Program {
    policy: Arc<Policy>,
    document: Document,
    url: String,
    main: String,
    isolated: String,
}

impl Program {
    fn new(snapshot: rules::Snapshot, url: String, top: &str, token: u64, enabled: bool) -> Self {
        let document = if enabled {
            snapshot.policy.document(&url, top)
        } else {
            Document::default()
        };
        let (document, scripts) = scripts(&url, document, token);
        Self {
            policy: snapshot.policy,
            document,
            url,
            main: scripts.main,
            isolated: scripts.isolated,
        }
    }
}

fn scripts(
    url: &str,
    mut document: Document,
    token: u64,
) -> (Document, mellow_blocking::PageScripts) {
    // The isolated binding handles both this document and inherited frames.
    // Leave the common runner only the procedural rules and scriptlets.
    let css = std::mem::take(&mut document.css);
    let mut scripts = page_scripts(url, &document);
    if document.generic || !css.is_empty() {
        scripts.isolated.push_str(&format!(
            "\n;((address,stylesheet,generic,token)=>{{\n{}\n}})({},{},{},{});",
            include_str!("selectors.js"),
            json!(url),
            json!(css),
            document.generic,
            token
        ));
    }
    // Subsequent binding calls only need the generic selector exceptions.
    let retained = Document {
        generic: document.generic,
        exceptions: document.exceptions,
        ..Default::default()
    };
    (retained, scripts)
}

#[test]
fn one_stylesheet_serves_the_document_and_inherited_frames() {
    let doc = Document {
        css: ".mellow-specific{display:none!important}".into(),
        generic: true,
        exceptions: vec![".allowed".into()],
        scriptlets: "globalThis.mainOnly=true;".into(),
        ..Default::default()
    };
    let (kept, scripts) = scripts("https://example.test/", doc, 7);
    assert_eq!(scripts.isolated.matches(".mellow-specific").count(), 1);
    assert!(!scripts.main.contains(".mellow-specific"));
    assert!(scripts.main.contains("mainOnly"));
    assert!(!scripts.isolated.contains("mainOnly"));
    assert!(kept.css.is_empty() && kept.scriptlets.is_empty());
    assert!(kept.generic);
    assert_eq!(kept.exceptions, [".allowed"]);
}

#[derive(Debug, PartialEq)]
enum Decision {
    Continue,
    FailNavigation,
    BlockFrame,
}

fn decision(main: bool, installed: bool, elapsed: Duration) -> Decision {
    if installed && elapsed < if main { MAIN_LIMIT } else { FRAME_LIMIT } {
        Decision::Continue
    } else if main {
        Decision::FailNavigation
    } else {
        Decision::BlockFrame
    }
}

#[test]
fn a_late_registration_cannot_win_a_race_with_the_expiry_tick() {
    for (main, limit, refusal) in [
        (true, MAIN_LIMIT, Decision::FailNavigation),
        (false, FRAME_LIMIT, Decision::BlockFrame),
    ] {
        assert_eq!(
            decision(main, true, limit - Duration::from_nanos(1)),
            Decision::Continue
        );
        assert_eq!(decision(main, false, Duration::ZERO), refusal);
        assert_eq!(decision(main, true, limit), refusal);
        assert_eq!(
            decision(main, true, limit + Duration::from_millis(1)),
            refusal
        );
    }
}

struct Held {
    callback: Callback,
    start: Instant,
    submitted: Duration,
    main: bool,
    url: String,
}

impl Held {
    fn finish(self, state: &State, ok: bool) {
        let elapsed = self.start.elapsed();
        if env::var_os("MELLOW_RULES_TIMING").is_some() {
            eprintln!(
                "rules hold {} {} us submitted {} us",
                if self.main { "main" } else { "frame" },
                elapsed.as_micros(),
                self.submitted.as_micros()
            );
        }
        match decision(self.main, ok, elapsed) {
            Decision::Continue => self.callback.cont(),
            Decision::BlockFrame => self.callback.cancel(),
            Decision::FailNavigation => {
                self.callback.cancel();
                state.emit(WebEvent::Failure {
                    url: self.url,
                    code: mellow_surface::RULES_UNUSABLE,
                });
            }
        }
    }
    fn expired(&self) -> bool {
        self.start.elapsed() >= if self.main { MAIN_LIMIT } else { FRAME_LIMIT }
    }
}

#[derive(Default)]
struct Installer {
    top: Option<(String, u64, bool)>,
    programs: BTreeMap<u64, Program>,
    next: u64,
    sessions: BTreeSet<String>,
    contexts: BTreeSet<(String, i64)>,
    // CDP command number -> session and whether the reply names a new script.
    waiting: BTreeMap<i32, (String, bool)>,
    registered: Vec<(String, String)>,
    held: Vec<Held>,
    paused: BTreeSet<String>,
    failed: bool,
}

fn configure(host: &BrowserHost, session: &str) {
    call(host, session, "Page.enable", json!({}));
    call(host, session, "Runtime.enable", json!({}));
    call(
        host,
        session,
        "Runtime.addBinding",
        json!({"name":BINDING,"executionContextName":WORLD}),
    );
    attach_frames(host, session);
}

fn register(
    host: &BrowserHost,
    session: &str,
    program: &Program,
    waiting: &mut BTreeMap<i32, (String, bool)>,
) {
    for (source, isolated) in [(&program.main, false), (&program.isolated, true)] {
        if source.is_empty() {
            continue;
        }
        let mut params = json!({"source":source});
        if isolated {
            params["worldName"] = WORLD.into();
        }
        let id = call(
            host,
            session,
            "Page.addScriptToEvaluateOnNewDocument",
            params,
        );
        waiting.insert(id, (session.into(), true));
    }
}

impl Installer {
    fn request(
        &mut self,
        host: &BrowserHost,
        url: String,
        top: &str,
        snapshot: rules::Snapshot,
        enabled: bool,
        main: bool,
    ) {
        let key = (top.to_owned(), snapshot.generation, enabled);
        if main && self.top.as_ref() != Some(&key) {
            self.top = Some(key);
            self.programs.clear();
            for (session, identifier) in self.registered.drain(..) {
                let id = call(
                    host,
                    &session,
                    "Page.removeScriptToEvaluateOnNewDocument",
                    json!({"identifier":identifier}),
                );
                self.waiting.insert(id, (session, false));
            }
        }
        if self.programs.values().any(|p| p.url == url) {
            return;
        }
        if self.programs.len() >= 256 {
            self.failed = true;
            return;
        }
        self.next += 1;
        let program = Program::new(snapshot, url, top, self.next, enabled);
        for session in &self.sessions {
            register(host, session, &program, &mut self.waiting);
        }
        self.programs.insert(self.next, program);
    }

    fn flush(&mut self, state: &State, host: &BrowserHost) {
        if self.waiting.is_empty() || self.failed {
            for held in self.held.drain(..) {
                held.finish(state, !self.failed);
            }
            if !self.failed {
                for session in std::mem::take(&mut self.paused) {
                    call(host, &session, "Runtime.runIfWaitingForDebugger", json!({}));
                }
            }
        }
    }

    fn message(&mut self, host: &BrowserHost, m: &Value) {
        if let Some(id) = m["id"].as_i64() {
            if let Some((session, added)) = self.waiting.remove(&(id as i32)) {
                if m.get("error").is_some() {
                    self.failed = true;
                } else if added {
                    if let Some(name) = m["result"]["identifier"].as_str() {
                        self.registered.push((session, name.into()));
                    } else {
                        self.failed = true;
                    }
                }
            }
            return;
        }
        let session = m["sessionId"].as_str().unwrap_or_default();
        let p = &m["params"];
        match m["method"].as_str().unwrap_or_default() {
            "Target.attachedToTarget" if p["targetInfo"]["type"] == "iframe" => {
                let Some(s) = p["sessionId"].as_str() else {
                    return;
                };
                self.sessions.insert(s.into());
                configure(host, s);
                for program in self.programs.values() {
                    register(host, s, program, &mut self.waiting);
                }
                self.paused.insert(s.into());
            }
            "Target.attachedToTarget" => {
                if let Some(s) = p["sessionId"].as_str() {
                    call(host, s, "Runtime.runIfWaitingForDebugger", json!({}));
                }
            }
            "Target.detachedFromTarget" => {
                let Some(s) = p["sessionId"].as_str() else {
                    return;
                };
                self.sessions.remove(s);
                self.paused.remove(s);
                self.contexts.retain(|(key, _)| key != s);
                self.registered.retain(|(key, _)| key != s);
                self.waiting.retain(|_, (key, _)| key != s);
            }
            "Runtime.executionContextCreated" if p["context"]["name"] == WORLD => {
                if let Some(id) = p["context"]["id"].as_i64() {
                    self.contexts.insert((session.into(), id));
                }
            }
            "Runtime.executionContextsCleared" => self.contexts.retain(|(key, _)| key != session),
            "Runtime.executionContextDestroyed" => {
                if let Some(id) = p["executionContextId"].as_i64() {
                    self.contexts.remove(&(session.into(), id));
                }
            }
            "Runtime.bindingCalled" if p["name"] == BINDING => {
                self.selectors(host, session, p);
            }
            _ => {}
        }
    }
    fn selectors(&self, host: &BrowserHost, session: &str, p: &Value) {
        let Some(id) = p["executionContextId"].as_i64() else {
            return;
        };
        if !self.contexts.contains(&(session.into(), id)) {
            return;
        }
        let Some(payload) = p["payload"].as_str().filter(|s| s.len() <= 65536) else {
            return;
        };
        let Ok((token, classes, ids)) =
            serde_json::from_str::<(u64, Vec<String>, Vec<String>)>(payload)
        else {
            return;
        };
        let Some(program) = self.programs.get(&token) else {
            return;
        };
        if classes.len() > 64 || ids.len() > 64 {
            return;
        }
        let selectors = program.policy.selectors(
            &program.document,
            &classes.iter().map(String::as_str).collect::<Vec<_>>(),
            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        if selectors.is_empty() {
            return;
        }
        let css = selectors
            .into_iter()
            .map(|s| format!("{s}{{display:none!important}}\n"))
            .collect::<String>();
        let expression = format!(
            "(()=>{{const s=new CSSStyleSheet();s.replaceSync({});document.adoptedStyleSheets=[...document.adoptedStyleSheets,s]}})()",
            json!(css)
        );
        call(
            host,
            session,
            "Runtime.evaluate",
            json!({"contextId":id,"expression":expression,"silent":true}),
        );
    }
}

wrap_dev_tools_message_observer! {
    struct Replies {state:Arc<State>}
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self,browser:Option<&mut Browser>,message:Option<&[u8]>)->i32{
            let _guard=Observing::new();
            if let Some(browser)=browser && let Some(host)=browser.host() && let Some(Ok(m))=message.map(serde_json::from_slice::<Value>){
                VIEWS.with_borrow_mut(|views|{
                    if let Some(installer)=views.get_mut(&browser.identifier()){
                        installer.message(&host,&m);
                        installer.flush(&self.state,&host);
                    }
                });
            }
            1
        }
    }
}

pub(super) struct Watch {
    id: i32,
    _registration: Registration,
}
impl Watch {
    pub fn new(
        browser: &Browser,
        host: &BrowserHost,
        state: Arc<State>,
        url: &str,
    ) -> Result<Self> {
        let id = browser.identifier();
        let _registration = host
            .add_dev_tools_message_observer(Some(&mut Replies::new(state.clone())))
            .context(rules::Unusable)?;
        let _guard = Observing::new();
        let mut installer = Installer::default();
        installer.sessions.insert(String::new());
        configure(host, "");
        if let Some(policy) = state.filters.lock().unwrap().next() {
            let url = without_fragment(url);
            installer.request(host, url.clone(), &url, policy, state.filtering(), true);
        }
        VIEWS.with_borrow_mut(|views| views.insert(id, installer));
        Ok(Self { id, _registration })
    }
    // Once Chromium has started a reload it can queue CDP replies until
    // commit. Install changed scripts before asking it to navigate. The IO
    // hook still checks the final request, including redirects.
    pub fn prepare(&self, state: &State, host: &BrowserHost, url: &str) -> bool {
        let Some(policy) = state.filters.lock().unwrap().next() else {
            return true;
        };
        let url = without_fragment(url);
        let _guard = Observing::new();
        VIEWS.with_borrow_mut(|views| {
            let Some(installer) = views.get_mut(&self.id) else {
                return false;
            };
            if installer.waiting.is_empty() {
                installer.request(host, url.clone(), &url, policy, state.filtering(), true);
            }
            installer.waiting.is_empty() && !installer.failed
        })
    }

    pub fn expire(&self, state: &State) {
        VIEWS.with_borrow_mut(|views| {
            if let Some(installer) = views.get_mut(&self.id) {
                for held in installer.held.extract_if(.., |h| h.expired()) {
                    held.finish(state, false);
                }
            }
        });
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(installer) = VIEWS.with_borrow_mut(|views| views.remove(&self.id)) {
            for held in installer.held {
                held.callback.cancel();
            }
        }
    }
}

fn without_fragment(url: &str) -> String {
    url.split('#').next().unwrap_or_default().into()
}

wrap_task! {
    struct Hold{browser:Browser,callback:Callback,start:Instant,state:Arc<State>,url:String,top:String,policy:rules::Snapshot,main:bool}
    impl Task{
        fn execute(&self){
            let _guard=Observing::new();
            VIEWS.with_borrow_mut(|views|{
                let mut held=Held{callback:self.callback.clone(),start:self.start,submitted:Duration::ZERO,main:self.main,url:self.url.clone()};
                if let Some(installer)=views.get_mut(&self.browser.identifier()) && let Some(host)=self.browser.host(){
                    installer.request(&host,without_fragment(&self.url),&without_fragment(&self.top),self.policy.clone(),self.state.filtering(),self.main);
                    held.submitted=self.start.elapsed();
                    installer.held.push(held);
                    installer.flush(&self.state,&host);
                }else{held.finish(&self.state,false);}
            });
        }
    }
}

pub(super) fn hold(
    state: &Arc<State>,
    browser: Option<&mut Browser>,
    callback: Option<&mut Callback>,
    request: &Request,
) -> ReturnValue {
    let start = Instant::now();
    if !state.web || state.once || state.tools.is_some() {
        return ReturnValue::CONTINUE;
    }
    let main = request.resource_type() == ResourceType::MAIN_FRAME;
    if !main && request.resource_type() != ResourceType::SUB_FRAME {
        return ReturnValue::CONTINUE;
    }
    let url = CefString::from(&request.url()).to_string();
    if !web_url(&url) {
        return ReturnValue::CONTINUE;
    }
    let Some((policy, top)) = state.filters.lock().unwrap().document(main, &url) else {
        return ReturnValue::CANCEL;
    };
    let (Some(browser), Some(callback)) = (browser, callback) else {
        return ReturnValue::CANCEL;
    };
    if post_task(
        ThreadId::UI,
        Some(&mut Hold::new(
            browser.clone(),
            callback.clone(),
            start,
            state.clone(),
            url,
            top,
            policy,
            main,
        )),
    ) == 1
    {
        ReturnValue::CONTINUE_ASYNC
    } else {
        ReturnValue::CANCEL
    }
}
