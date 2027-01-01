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

// DevTools defers new script registrations during a main-frame navigation
// until it commits. Install this entry point once, before the first request.
// The isolated world identifies the document and stops synchronously before
// any site script. Only the helper can supply and run its verified program.
const ENTRY: &str = r#"
(function mellowDocument() {
    if (window !== top || !/^https?:/.test(location.href)) return;
    mellowSelectors('!' + location.href.split('#', 1)[0]);
    debugger;
})();
"#;

struct ExecutionContext {
    frame: String,
    unique: String,
    isolated: bool,
}

struct Entry {
    start: Instant,
    url: String,
    world: i64,
    installing: bool,
}

struct Pending {
    request: u64,
    token: u64,
    program: Program,
}

#[derive(Default)]
struct Installer {
    // Only the main document pauses. A sibling frame can begin while V8 is
    // paused and silently skip a second debugger statement in that renderer.
    pending: Option<Pending>,
    active: Option<u64>,
    sessions: BTreeSet<String>,
    registered: Vec<(String, String)>,
    programs: BTreeMap<u64, Program>,
    next: u64,
    contexts: BTreeMap<(String, i64), ExecutionContext>,
    waiting: BTreeMap<i32, (String, RegistrationCommand)>,
    entry: Option<Entry>,
    evaluating: BTreeSet<i32>,
    held: Vec<Held>,
    paused: BTreeSet<String>,
    failed: bool,
}

enum RegistrationCommand {
    Setup,
    Entry,
    Frame(u64),
    Remove,
}

fn register_frames(
    host: &BrowserHost,
    session: &str,
    program: &Program,
    token: u64,
    waiting: &mut BTreeMap<i32, (String, RegistrationCommand)>,
) {
    // These scripts survive a top-level navigation, so they must never
    // execute in a new main document, even on a reload of the same URL.
    for (source, isolated) in [(&program.main, false), (&program.isolated, true)] {
        if source.is_empty() {
            continue;
        }
        let mut params = json!({"source":format!("if(window !== top){{\n{source}\n}}")});
        if isolated {
            params["worldName"] = WORLD.into();
        }
        let id = call(
            host,
            session,
            "Page.addScriptToEvaluateOnNewDocument",
            params,
        );
        waiting.insert(id, (session.into(), RegistrationCommand::Frame(token)));
    }
}

fn evaluated(reply: &Value) -> bool {
    reply.get("error").is_none()
        && reply["result"].get("exceptionDetails").is_none()
        && reply["result"]["result"]["type"].is_string()
}

impl Installer {
    fn configure(&mut self, host: &BrowserHost, session: &str) {
        self.sessions.insert(session.into());
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            (
                "Runtime.addBinding",
                json!({"name": BINDING, "executionContextName": WORLD}),
            ),
        ] {
            let id = call(host, session, method, params);
            self.waiting
                .insert(id, (session.into(), RegistrationCommand::Setup));
        }
        if session.is_empty() {
            for (method, params) in [
                ("Debugger.enable", json!({"maxScriptsCacheSize": 0})),
                (
                    "Page.addScriptToEvaluateOnNewDocument",
                    json!({"source": ENTRY, "worldName": WORLD}),
                ),
            ] {
                let id = call(host, session, method, params);
                let kind = if method == "Debugger.enable" {
                    RegistrationCommand::Setup
                } else {
                    RegistrationCommand::Entry
                };
                self.waiting.insert(id, (session.into(), kind));
            }
        }
        attach_frames(host, session);
    }

    fn request(
        &mut self,
        host: &BrowserHost,
        url: String,
        top: &str,
        snapshot: rules::Snapshot,
        enabled: bool,
        main: bool,
        request: u64,
    ) -> bool {
        if main {
            // Keep the previous document's frames and selector tokens intact
            // until the replacement commits, including across redirects.
            self.next += 1;
            self.pending = Some(Pending {
                request,
                token: self.next,
                program: Program::new(snapshot, url, top, self.next, enabled),
            });
            return true;
        }
        // A late frame task cannot install the outgoing document's scripts
        // in a new page, even when both pages use the same policy and URL.
        if self.active != Some(request) {
            return false;
        }
        if self.programs.values().any(|p| p.url == url) {
            return true;
        }
        if self.programs.len() >= 256 {
            return false;
        }
        self.next += 1;
        let program = Program::new(snapshot, url, top, self.next, enabled);
        self.add(host, self.next, program);
        true
    }

    fn add(&mut self, host: &BrowserHost, token: u64, program: Program) {
        for session in &self.sessions {
            register_frames(host, session, &program, token, &mut self.waiting);
        }
        self.programs.insert(token, program);
    }

    fn remove(&mut self, host: &BrowserHost, target: String, identifier: &str) {
        let id = call(
            host,
            &target,
            "Page.removeScriptToEvaluateOnNewDocument",
            json!({"identifier":identifier}),
        );
        self.waiting
            .insert(id, (target, RegistrationCommand::Remove));
    }

    fn flush(&mut self, state: &State, host: &BrowserHost) {
        // During top navigation Chromium can defer replies for the outgoing
        // document until commit. Only the permanent entry gates that request.
        let ready = self.waiting.is_empty();
        let startup = !ready
            && self.waiting.values().any(|(s, c)| {
                s.is_empty() && matches!(c, RegistrationCommand::Setup | RegistrationCommand::Entry)
            });
        for held in self
            .held
            .extract_if(.., |h| self.failed || ready || (h.main && !startup))
        {
            held.finish(state, !self.failed);
        }
        if self.failed {
            self.refuse(state);
            return;
        }
        if !ready {
            return;
        }
        // Resume can overtake Runtime.evaluate. Wait for both worlds and
        // inherited frame registrations before letting Blink proceed.
        if self.evaluating.is_empty()
            && let Some(entry) = &self.entry
            && entry.installing
        {
            if entry.start.elapsed() >= MAIN_LIMIT {
                self.refuse(state);
                return;
            }
            self.entry = None;
            call(host, "", "Debugger.resume", json!({}));
        }
        for session in std::mem::take(&mut self.paused) {
            call(host, &session, "Runtime.runIfWaitingForDebugger", json!({}));
        }
    }

    fn context(&mut self, session: &str, c: &Value) {
        let (Some(id), Some(frame), Some(unique)) = (
            c["id"].as_i64(),
            c["auxData"]["frameId"].as_str(),
            c["uniqueId"].as_str(),
        ) else {
            return;
        };
        let isolated = c["name"] == WORLD && c["auxData"]["type"] == "isolated";
        if isolated || c["auxData"]["isDefault"] == true {
            self.contexts.insert(
                (session.into(), id),
                ExecutionContext {
                    frame: frame.into(),
                    unique: unique.into(),
                    isolated,
                },
            );
        }
    }

    fn worlds(&self, id: i64) -> Option<(&str, &str)> {
        let isolated = self
            .contexts
            .get(&(String::new(), id))
            .filter(|c| c.isolated)?;
        let mut main = self.contexts.iter().filter(|((session, _), c)| {
            session.is_empty() && !c.isolated && c.frame == isolated.frame
        });
        let (_, world) = main.next()?;
        // Never guess between documents during a context replacement.
        main.next()
            .is_none()
            .then_some((&world.unique, &isolated.unique))
    }

    fn binding(&mut self, host: &BrowserHost, session: &str, p: &Value) {
        let (Some(id), Some(payload)) = (p["executionContextId"].as_i64(), p["payload"].as_str())
        else {
            return;
        };
        if let Some(url) = payload.strip_prefix('!')
            && session.is_empty()
        {
            // Runtime.addBinding restricts this callback to WORLD. Retain the
            // entry even if context creation was missed, so begin fails closed.
            self.entry = Some(Entry {
                start: Instant::now(),
                url: url.into(),
                world: id,
                installing: false,
            });
        } else if let Some(world) = self
            .contexts
            .get(&(session.into(), id))
            .filter(|c| c.isolated)
        {
            self.selectors(host, session, &world.unique, payload);
        }
    }

    fn begin(&mut self, host: &BrowserHost, state: &State, p: &Value) {
        // Leave the inspector's own breakpoints alone. A page debugger
        // statement cannot choose an execution context or request a program.
        let Some(entry) = self.entry.as_ref() else {
            if host.has_dev_tools() == 0 {
                call(host, "", "Debugger.resume", json!({}));
            }
            return;
        };
        let Some(Pending {
            request,
            token,
            program,
        }) = self.pending.take()
        else {
            self.refuse(state);
            return;
        };
        let Some((main, isolated)) = self.worlds(entry.world) else {
            self.refuse(state);
            return;
        };
        if entry.installing
            || entry.url != program.url
            || !state
                .filters
                .lock()
                .unwrap()
                .committed(request, &program.policy)
            || p["callFrames"][0]["functionName"] != "mellowDocument"
        {
            self.refuse(state);
            return;
        }
        let (main, isolated) = (main.to_owned(), isolated.to_owned());
        self.entry.as_mut().unwrap().installing = true;
        self.active = Some(request);
        for (target, identifier) in std::mem::take(&mut self.registered) {
            self.remove(host, target, &identifier);
        }
        self.programs.clear();
        for (unique, source) in [(&main, &program.main), (&isolated, &program.isolated)] {
            if !source.is_empty() {
                let id = call(
                    host,
                    "",
                    "Runtime.evaluate",
                    json!({
                        "uniqueContextId":unique,"expression":source,"silent":true,"disableBreaks":true
                    }),
                );
                self.evaluating.insert(id);
            }
        }
        self.add(host, token, program);
    }

    fn refuse(&mut self, state: &State) {
        if let Some(entry) = self.entry.take() {
            state.emit(WebEvent::Failure {
                url: entry.url,
                code: mellow_surface::RULES_UNUSABLE,
            });
            state.failed.store(true, Ordering::Release);
        }
    }

    fn clear(&mut self, session: &str) {
        self.contexts.retain(|(s, _), _| s != session);
        if session.is_empty() {
            self.entry = None;
            self.evaluating.clear();
        }
    }

    fn message(&mut self, host: &BrowserHost, state: &State, m: &Value) {
        if let Some(id) = m["id"].as_i64() {
            if let Some((target, command)) = self.waiting.remove(&(id as i32)) {
                if m.get("error").is_some() {
                    self.failed = true;
                } else if matches!(
                    command,
                    RegistrationCommand::Entry | RegistrationCommand::Frame(_)
                ) {
                    let Some(identifier) = m["result"]["identifier"].as_str() else {
                        self.failed = true;
                        return;
                    };
                    if let RegistrationCommand::Frame(token) = command {
                        if self.programs.contains_key(&token) {
                            self.registered.push((target, identifier.into()));
                        } else {
                            // Late reply for a frame of the outgoing document.
                            self.remove(host, target, identifier);
                        }
                    }
                }
            } else if self.evaluating.remove(&(id as i32)) && !evaluated(m) {
                self.refuse(state);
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
                self.configure(host, s);
                for (&token, program) in &self.programs {
                    register_frames(host, s, program, token, &mut self.waiting);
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
                self.paused.remove(s);
                self.clear(s);
                self.waiting.retain(|_, (key, _)| key != s);
                self.sessions.remove(s);
                self.registered.retain(|(key, _)| key != s);
            }
            "Runtime.executionContextCreated" => self.context(session, &p["context"]),
            "Runtime.executionContextsCleared" => self.clear(session),
            "Runtime.executionContextDestroyed" => {
                if let Some(id) = p["executionContextId"].as_i64() {
                    self.contexts.remove(&(session.into(), id));
                }
            }
            "Runtime.bindingCalled" if p["name"] == BINDING => self.binding(host, session, p),
            "Debugger.paused" if session.is_empty() => self.begin(host, state, p),
            _ => {}
        }
    }
    fn selectors(&self, host: &BrowserHost, session: &str, unique: &str, payload: &str) {
        if payload.len() > 65536 {
            return;
        }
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
            json!({"uniqueContextId":unique,"expression":expression,"silent":true}),
        );
    }
}

wrap_dev_tools_message_observer! {
    struct Replies {state:Arc<State>}
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self,browser:Option<&mut Browser>,message:Option<&[u8]>)->i32{
            let _guard=Observing::new();
            if let Some(browser)=browser && let Some(host)=browser.host() && let Some(Ok(m))=message.map(serde_json::from_slice::<Value>){
                self.state.forms.lock().unwrap().message(&self.state,&host,&m);
                VIEWS.with_borrow_mut(|views|{
                    if let Some(installer)=views.get_mut(&browser.identifier()){
                        installer.message(&host,&self.state,&m);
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
    pub fn new(browser: &Browser, host: &BrowserHost, state: Arc<State>) -> Result<Self> {
        let id = browser.identifier();
        let _registration = host
            .add_dev_tools_message_observer(Some(&mut Replies::new(state.clone())))
            .context(rules::Unusable)?;
        let _guard = Observing::new();
        let mut installer = Installer::default();
        if state.web && !state.once && state.tools.is_none() {
            installer.configure(host, "");
        }
        VIEWS.with_borrow_mut(|views| views.insert(id, installer));
        Ok(Self { id, _registration })
    }
    pub fn expire(&self, state: &State) {
        VIEWS.with_borrow_mut(|views| {
            if let Some(installer) = views.get_mut(&self.id) {
                if installer
                    .entry
                    .as_ref()
                    .is_some_and(|entry| entry.start.elapsed() >= MAIN_LIMIT)
                {
                    installer.refuse(state);
                }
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
    struct Hold{browser:Browser,callback:Callback,start:Instant,state:Arc<State>,url:String,top:String,policy:rules::Snapshot,main:bool,request:u64}
    impl Task{
        fn execute(&self){
            let _guard=Observing::new();
            VIEWS.with_borrow_mut(|views|{
                let mut held=Held{callback:self.callback.clone(),start:self.start,submitted:Duration::ZERO,main:self.main,url:self.url.clone()};
                if let Some(installer)=views.get_mut(&self.browser.identifier()) && let Some(host)=self.browser.host(){
                    if !installer.request(&host,without_fragment(&self.url),&without_fragment(&self.top),self.policy.clone(),self.state.filtering(),self.main,self.request){held.finish(&self.state,false);return;}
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
    let Some((policy, top, request_id)) = state.filters.lock().unwrap().document(main, &url) else {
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
            request_id,
        )),
    ) == 1
    {
        ReturnValue::CONTINUE_ASYNC
    } else {
        ReturnValue::CANCEL
    }
}

#[test]
fn evaluation_exceptions_are_installation_failures() {
    assert!(evaluated(
        &json!({"result":{"result":{"type":"undefined"}}})
    ));
    assert!(!evaluated(&json!({"error":{"message":"context gone"}})));
    assert!(!evaluated(
        &json!({"result":{"result":{"type":"object"},"exceptionDetails":{"text":"Uncaught"}}})
    ));
    assert!(!evaluated(&json!({"result":{}})));
}

#[test]
fn execution_worlds_must_belong_to_one_frame_in_the_root_target() {
    let mut installer = Installer::default();
    let main = |id, frame: &str| json!({"id":id,"uniqueId":format!("main-{id}"),"auxData":{"frameId":frame,"isDefault":true}});
    installer.context("",&json!({"id":7,"uniqueId":"isolated","name":WORLD,"auxData":{"frameId":"page","type":"isolated"}}));
    installer.context("other", &main(1, "page"));
    installer.context("", &main(2, "sibling"));
    assert_eq!(installer.worlds(7), None);
    installer.context("", &main(3, "page"));
    assert_eq!(installer.worlds(7), Some(("main-3", "isolated")));
    assert_eq!(installer.worlds(3), None);
    installer.context("", &main(4, "page"));
    assert_eq!(installer.worlds(7), None);
}
