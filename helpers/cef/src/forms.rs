//! Sign-in for the active top document only. The isolated object is an
//! engine handle, never installed on window or disclosed to a page. CDP
//! receives static function source and native call arguments separately.
use super::{
    devtools::{self, Observing, call},
    save::{Message, Offer},
    *,
};
use mellow_surface::forms::{
    self, Capabilities, Command, Document, Event, Form, Reason, Role, Target, Values,
};
use serde_json::{Value as Json, json};
use std::num::NonZeroU32;

const WORLD: &str = "MellowSignIn";
const LIMIT: Duration = Duration::from_secs(60);

// The isolated closure retains a prepared target, never a value. Even a
// navigation or focus change inside a synchronous input handler revokes it.
const INSTALL: &str = r#"
// A reinstalled world can still hold the previous instance. Never read an
// element that the page gave this name.
if (Object.hasOwn(globalThis, "mellowSession")) mellowSession.stop();
const api = mellowForms(document);
const send = mellowPrivate;
let report, waiting, choice, started = false, alive = true;
const listeners = new AbortController();
const cancel = () => { choice = null; };
const stop = () => {
    alive = false;
    listeners.abort();
    cancel();
    api.stop();
    if (waiting) waiting(null);
    waiting = null;
};
function start() {
    started = true;
    const options = {capture:true, signal:listeners.signal};
    addEventListener("pagehide", stop, options);
    addEventListener("blur", cancel, options);
    addEventListener("visibilitychange", cancel, options);
    navigation.addEventListener("navigate", stop, options);
    api.watch(data => {
        if (waiting) {
            waiting(data);
            waiting = null;
        } else {
            report = data;
        }
    });
}
function current(target) {
    return alive && isSecureContext && self === top &&
        self.origin === target.document.origin && location.origin === self.origin &&
        !navigation.transition && Document.prototype.hasFocus.call(document);
}
// The page may keep its focus in a form that is gone by now. While the
// owner answers, the browser window can have the focus instead.
const here = () => alive && isSecureContext && self === top &&
    self.origin === origin && location.origin === origin;
let offered;
if (submits) {
    addEventListener("pagehide", stop, {capture:true, signal:listeners.signal});
    api.watchSubmits(offer => {
        if (offered !== undefined) api.drop(offered);
        offered = offer.id;
        send(page, JSON.stringify(offer));
    }, () => here() && Document.prototype.hasFocus.call(document));
}
return globalThis.mellowSession = {
    stop,
    // Only a static call arrives here. The login leaves on the private
    // channel, never as the result of this function.
    take(ticket, id) {
        const login = api.take(id, here);
        if (login) send(page, ticket, login.username, login.password);
        else send(page, ticket);
    },
    drop(id) { api.drop(id); },
    read() {
        if (!alive) return null;
        if (!started) start();
        if (!report) return new Promise(resolve => { waiting = resolve; });
        const data = report;
        report = null;
        return data;
    },
    prepare(ticket, target) {
        cancel();
        if (!current(target) || !api.prepare(target)) return false;
        choice = {ticket, target, expires:performance.now() + 60000};
        return true;
    },
    fill(ticket, values) {
        const request = choice;
        if (!request || request.ticket !== ticket) return "Refused";
        const guard = () => request === choice && performance.now() < request.expires &&
            current(request.target);
        try { return api.fill(request.target, values, guard); }
        catch { return "Partial"; }
        finally { cancel(); }
    }
};
"#;

#[derive(Default)]
pub(super) struct Session {
    watch: Option<Watch>,
    generation: u64,
    last_ticket: u64,
    last_offer: u64,
    page: Option<Page>,
    // Chromium can reuse a world across panel openings. Keep only the
    // engine identity and require a fresh handle from each installation.
    context: Option<World>,
}

#[derive(Clone, Copy)]
struct Watch {
    generation: u64,
    forms: bool,
    submits: bool,
}

struct World {
    frame: String,
    id: i64,
    unique: String,
}

struct Page {
    document: Document,
    frame: String,
    object: Option<String>,
    setup: Option<(i32, Setup)>,
    read: Option<i32>,
    report: Option<(u64, Vec<Form>)>,
    pending: Option<Choice>,
    offer: Option<Offer>,
    submits: bool,
}

enum Setup {
    Tree,
    World,
    Install,
}
struct Choice {
    ticket: u64,
    target: Target,
    focus: NonZeroU32,
    start: Instant,
    step: Step,
}
enum Step {
    Preparing(i32),
    Ready,
    Sent(i32),
}

fn origin(browser: &Browser, host: &BrowserHost) -> Option<String> {
    if browser.is_loading() != 0 || host.has_dev_tools() != 0 {
        return None;
    }
    let entry = host.visible_navigation_entry()?;
    let status = entry.sslstatus()?;
    let frame = browser.main_frame()?;
    if frame.is_main() != 1
        || frame.is_valid() != 1
        || entry.is_valid() != 1
        || status.is_secure_connection() != 1
        || is_cert_status_error(status.cert_status()) != 0
        || status.content_status() != SslContentStatus::NORMAL_CONTENT
    {
        return None;
    }
    let url = Url::parse(&CefString::from(&entry.url()).to_string()).ok()?;
    let live = Url::parse(&CefString::from(&frame.url()).to_string()).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && live == url)
        .then(|| url.origin().ascii_serialization())
}

impl Session {
    pub fn leaving(&mut self) {
        self.page = None;
    }

    /// Another document replaced the page. Submissions are watched only in
    /// the document that the shell chose. It has to ask again for this one.
    pub fn committed(&mut self) {
        self.leaving();
        if self.watch.is_some_and(|watch| !watch.forms) {
            self.watch = None;
        }
    }

    /// The renderer's answers on the private channel. They count only for
    /// the installation that the browser process knows about.
    pub fn private(&mut self, state: &State, message: Message) {
        let Some(page) = &mut self.page else { return };
        if !page.submits || page.object.is_none() {
            return;
        }
        match message {
            Message::Offered { page: top, offer } if top == page.document.top => {
                let Some(ticket) = self.last_offer.checked_add(1) else {
                    return;
                };
                page.refuse_offer(state);
                page.offer = Offer::read(&offer, &page.document, ticket, Instant::now());
                if page.offer.is_some() {
                    self.last_offer = ticket;
                }
            }
            Message::Released {
                page: top,
                ticket,
                login,
            } if top == page.document.top
                && page
                    .offer
                    .as_ref()
                    .is_some_and(|offer| offer.ticket == ticket && offer.taken()) =>
            {
                let late = page.offer.as_ref().unwrap().expired(Instant::now());
                if late || login.is_none() {
                    page.refuse_offer(state);
                    return;
                }
                let values = page.offer.take().unwrap().values(login.unwrap());
                state.output.form(match values {
                    Some(values) => Event::Values { ticket, values },
                    None => Event::Refused {
                        ticket,
                        reason: Reason::Stale,
                    },
                });
            }
            _ => {}
        }
    }

    pub fn stop(&mut self, host: &BrowserHost) {
        self.watch = None;
        if let Some(page) = self.page.take() {
            let _guard = Observing::new();
            if let Some(object) = page.object {
                call(
                    host,
                    "",
                    "Runtime.callFunctionOn",
                    json!({"objectId":object,"functionDeclaration":"function(){this.stop()}","silent":true}),
                );
            }
            call(
                host,
                "",
                "Runtime.releaseObjectGroup",
                json!({"objectGroup":WORLD}),
            );
        }
    }

    pub fn tick(&mut self, state: &State, browser: &Browser, host: &BrowserHost, blocked: bool) {
        let Some(watch) = self.watch else { return };
        if blocked || host.has_dev_tools() != 0 {
            self.stop(host);
            return;
        }
        let _guard = Observing::new();
        if self.page.is_none() {
            let Some(origin) = origin(browser, host) else {
                if browser.is_loading() == 0 {
                    self.stop(host);
                    state
                        .output
                        .form(Event::Capabilities(Capabilities::default()));
                }
                return;
            };
            let Some(next) = self.generation.checked_add(1) else {
                return;
            };
            self.generation = next;
            let document = Document {
                generation: watch.generation,
                frame_id: 0,
                top: next,
                frame: next,
                top_origin: origin.clone(),
                origin,
            };
            if !document.valid() {
                return;
            }
            self.page = Some(Page {
                document,
                frame: String::new(),
                object: None,
                setup: Some((call(host, "", "Page.getFrameTree", json!({})), Setup::Tree)),
                read: None,
                report: None,
                pending: None,
                offer: None,
                submits: watch.submits,
            });
            return;
        }
        let page = self.page.as_mut().unwrap();
        if page
            .pending
            .as_ref()
            .is_some_and(|p| p.start.elapsed() >= LIMIT)
        {
            page.refuse(state, Reason::Stale);
        }
        if let Some(offer) = &mut page.offer {
            if offer.expired(Instant::now()) {
                page.discard(state, host);
            } else if origin(browser, host).as_ref() == Some(&page.document.origin) && offer.ask() {
                // A new address in the same document looks like the start of
                // a navigation to the shell. This document is still here.
                state.output.form(Event::Capabilities(Capabilities {
                    fill: watch.forms,
                    submits: true,
                    ..Default::default()
                }));
                state.output.form(Event::Submitted {
                    ticket: offer.ticket,
                    source: offer.source.clone(),
                });
            }
        }
        if watch.forms
            && let Some(object) = &page.object
            && page.read.is_none()
        {
            // Await the next coalesced change. Idle documents cause no calls.
            page.read = Some(call(
                host,
                "",
                "Runtime.callFunctionOn",
                json!({
                    "objectId":object, "functionDeclaration":"function(){return this.read()}",
                    "returnByValue":true,"awaitPromise":true,"silent":true
                }),
            ));
        }
    }

    pub fn message(&mut self, state: &State, host: &BrowserHost, message: &Json) {
        if message.get("sessionId").is_some() {
            return;
        }
        let p = &message["params"];
        match message["method"].as_str() {
            Some("Runtime.executionContextCreated") => {
                let c = &p["context"];
                if c["name"] == WORLD
                    && c["auxData"]["type"] == "isolated"
                    && let Some(frame) = c["auxData"]["frameId"].as_str()
                    && let (Some(id), Some(unique)) = (c["id"].as_i64(), c["uniqueId"].as_str())
                {
                    self.context = Some(World {
                        id,
                        unique: unique.to_owned(),
                        frame: frame.to_owned(),
                    });
                }
                return;
            }
            Some("Runtime.executionContextsCleared") => {
                self.context = None;
                self.leaving();
                return;
            }
            Some("Runtime.executionContextDestroyed")
                if self
                    .context
                    .as_ref()
                    .is_some_and(|world| p["executionContextId"] == world.id) =>
            {
                self.context = None;
                self.leaving();
                return;
            }
            Some(
                "Page.frameStartedNavigating"
                | "Page.frameDetached"
                | "Page.navigatedWithinDocument",
            ) if self
                .page
                .as_ref()
                .is_some_and(|page| p["frameId"] == page.frame) =>
            {
                // A site often changes its address once a sign-in succeeds.
                // The document and the submitted login stay the same.
                if message["method"] == "Page.navigatedWithinDocument"
                    && self.watch.is_some_and(|watch| !watch.forms)
                {
                    return;
                }
                self.leaving();
                return;
            }
            Some(_) => return,
            None => {}
        }
        let Some(page) = &mut self.page else { return };
        let Some(id) = message["id"].as_i64().and_then(|n| i32::try_from(n).ok()) else {
            return;
        };
        if page
            .setup
            .as_ref()
            .is_some_and(|(expected, _)| *expected == id)
        {
            if page
                .install(host, &message["result"], self.context.as_ref())
                .is_none()
            {
                self.stop(host);
                state
                    .output
                    .form(Event::Capabilities(Capabilities::default()));
            }
            return;
        }
        let result = &message["result"]["result"]["value"];
        if page.read == Some(id) {
            page.read = None;
            if message.get("error").is_some()
                || message["result"].get("exceptionDetails").is_some()
                || result.is_null()
            {
                self.stop(host);
            } else {
                page.publish(state, result);
            }
            return;
        }
        let Some(choice) = &mut page.pending else {
            return;
        };
        match choice.step {
            Step::Preparing(sent) if sent == id => {
                if result == true && choice.start.elapsed() < LIMIT {
                    choice.step = Step::Ready;
                    state.output.form(Event::Prepared {
                        ticket: choice.ticket,
                        target: choice.target.clone(),
                    });
                } else {
                    page.refuse(state, Reason::Stale);
                }
            }
            Step::Sent(sent) if sent == id => {
                if result == "Filled" {
                    state.output.form(Event::Filled {
                        ticket: choice.ticket,
                        roles: choice.target.roles(),
                    });
                    page.pending = None;
                } else {
                    page.refuse(
                        state,
                        if result == "Refused" {
                            Reason::Unsafe
                        } else {
                            Reason::Partial
                        },
                    );
                }
            }
            _ => {}
        }
    }
}

fn top_frame<'a>(frame: &'a Json, origin: &str) -> Option<&'a str> {
    if frame["securityOrigin"] != origin
        || frame.get("parentId").is_some()
        || frame.get("unreachableUrl").is_some()
        || frame["secureContextType"] != "Secure"
    {
        return None;
    }
    frame["id"].as_str().filter(|id| !id.is_empty())
}

impl Page {
    fn install(
        &mut self,
        host: &BrowserHost,
        result: &Json,
        context: Option<&World>,
    ) -> Option<()> {
        let (_, step) = self.setup.take()?;
        self.setup = match step {
            Setup::Tree => {
                let frame = &result["frameTree"]["frame"];
                self.frame = top_frame(frame, &self.document.origin)?.into();
                Some((
                    call(
                        host,
                        "",
                        "Page.createIsolatedWorld",
                        json!({"frameId":self.frame,"worldName":WORLD}),
                    ),
                    Setup::World,
                ))
            }
            Setup::World => {
                let World { id, unique, frame } = context?;
                if result["executionContextId"] != *id || *frame != self.frame {
                    return None;
                }
                let expression = [
                    "((page,origin,submits)=>{",
                    forms::script(),
                    INSTALL,
                    "})(",
                    &self.document.top.to_string(),
                    ",",
                    &json!(self.document.origin).to_string(),
                    ",",
                    &self.submits.to_string(),
                    ")",
                ]
                .concat();
                Some((
                    call(
                        host,
                        "",
                        "Runtime.evaluate",
                        json!({"uniqueContextId":unique,"expression":expression,"objectGroup":WORLD,"silent":true,"disableBreaks":true}),
                    ),
                    Setup::Install,
                ))
            }
            Setup::Install => {
                if result.get("exceptionDetails").is_some() {
                    return None;
                }
                self.object = Some(result["result"]["objectId"].as_str()?.into());
                None
            }
        };
        Some(())
    }

    fn publish(&mut self, state: &State, result: &Json) {
        let (Some(revision), Some(overflow), Some(forms)) = (
            result["revision"].as_u64(),
            result["overflow"].as_bool(),
            serde_json::from_value::<Vec<Form>>(result["forms"].clone()).ok(),
        ) else {
            return;
        };
        let event = Event::Forms {
            document: self.document.clone(),
            revision,
            forms: forms.clone(),
            overflow,
        };
        if !event.valid() {
            return;
        }
        self.report = (!overflow).then_some((revision, forms));
        state.output.form(event);
    }

    fn refuse(&mut self, state: &State, reason: Reason) {
        if let Some(choice) = self.pending.take() {
            state.output.form(Event::Refused {
                ticket: choice.ticket,
                reason,
            });
        }
    }

    /// Forget an offer. Only a login that was asked for needs an answer.
    fn refuse_offer(&mut self, state: &State) {
        if let Some(offer) = self.offer.take()
            && offer.taken()
        {
            state.output.form(Event::Refused {
                ticket: offer.ticket,
                reason: Reason::Stale,
            });
        }
    }

    /// Forget an offer here and in its document.
    fn discard(&mut self, state: &State, host: &BrowserHost) {
        if let (Some(offer), Some(object)) = (&self.offer, &self.object) {
            call(
                host,
                "",
                "Runtime.callFunctionOn",
                json!({
                    "objectId":object,"functionDeclaration":"function(id){this.drop(id)}",
                    "arguments":[{"value":offer.id}],"silent":true
                }),
            );
        }
        self.refuse_offer(state);
    }

    /// The owner confirmed this save. Ask its own document for the login.
    fn take(&mut self, host: &BrowserHost, ticket: u64) -> bool {
        let (Some(offer), Some(object)) = (&mut self.offer, &self.object) else {
            return false;
        };
        if offer.ticket != ticket || !offer.take(Instant::now()) {
            return false;
        }
        call(
            host,
            "",
            "Runtime.callFunctionOn",
            json!({
                "objectId":object,"functionDeclaration":"function(ticket,id){this.take(ticket,id)}",
                "arguments":[{"value":ticket},{"value":offer.id}],"silent":true
            }),
        );
        true
    }

    fn current(&self, target: &Target) -> bool {
        self.document == target.document
            && self.document.top_level()
            && self.report.as_ref().is_some_and(|(revision, forms)| {
                *revision == target.revision && forms.iter().any(|form| target.matches(form))
            })
    }
}

pub(super) fn dispatch(
    state: &State,
    browser: &Browser,
    host: &BrowserHost,
    blocked: bool,
    command: Command,
) {
    if !command.valid() {
        return;
    }
    let mut session = state.forms.lock().unwrap();
    let (ticket, target, values) = match command {
        Command::Watch {
            generation,
            forms,
            submits,
        } => {
            session.stop(host);
            if forms || submits {
                let ready = !blocked && host.has_dev_tools() == 0;
                state.output.form(Event::Capabilities(Capabilities {
                    fill: ready && forms,
                    submits: ready && submits,
                    ..Default::default()
                }));
                if ready {
                    session.watch = Some(Watch {
                        generation,
                        forms,
                        submits,
                    });
                }
            }
            return;
        }
        Command::Drop { ticket } => {
            if let Some(page) = &mut session.page {
                if page.pending.as_ref().is_some_and(|p| p.ticket == ticket) {
                    page.pending = None;
                }
                if page.offer.as_ref().is_some_and(|o| o.ticket == ticket) {
                    let _guard = Observing::new();
                    page.discard(state, host);
                }
            }
            return;
        }
        Command::Take { ticket } => {
            let _guard = Observing::new();
            let taken = !blocked
                && session.page.as_mut().is_some_and(|page| {
                    origin(browser, host).as_ref() == Some(&page.document.origin)
                        && page.take(host, ticket)
                });
            if !taken {
                state.output.form(Event::Refused {
                    ticket,
                    reason: Reason::Stale,
                });
            }
            return;
        }
        Command::Prepare { ticket, target } if ticket > session.last_ticket => {
            session.last_ticket = ticket;
            (ticket, target, None)
        }
        Command::Fill {
            ticket,
            target,
            values,
        } => (ticket, target, Some(values)),
        Command::Capture { ticket, .. }
        | Command::InspectUsername { ticket }
        | Command::Prepare { ticket, .. } => {
            state.output.form(Event::Refused {
                ticket,
                reason: Reason::Unsupported,
            });
            return;
        }
    };
    let stale = || {
        state.output.form(Event::Refused {
            ticket,
            reason: Reason::Stale,
        })
    };
    let Some(page) = &mut session.page else {
        return stale();
    };
    let Some(object) = page.object.as_deref() else {
        return stale();
    };
    let Some(focus) = state.sign_in_focus(browser) else {
        return stale();
    };
    if blocked
        || !page.current(&target)
        || origin(browser, host).as_ref() != Some(&page.document.origin)
    {
        return stale();
    }
    let Some(values) = values else {
        let _guard = Observing::new();
        let id = call(
            host,
            "",
            "Runtime.callFunctionOn",
            json!({
                "objectId":object,"functionDeclaration":"function(ticket,target){return this.prepare(ticket,target)}",
                "arguments":[{"value":ticket.to_string()},{"value":target}],
                "returnByValue":true,"silent":true
            }),
        );
        page.pending = Some(Choice {
            ticket,
            target,
            focus,
            start: Instant::now(),
            step: Step::Preparing(id),
        });
        return;
    };
    let Some(mut choice) = page.pending.take() else {
        return stale();
    };
    if choice.ticket != ticket
        || choice.target != target
        || choice.focus != focus
        || !matches!(choice.step, Step::Ready)
        || choice.start.elapsed() >= LIMIT
    {
        return stale();
    }
    let Some(mut args) = arguments(object, ticket, values) else {
        return stale();
    };
    let id = devtools::next_id();
    choice.step = Step::Sent(id);
    page.pending = Some(choice);
    // This call can synchronously re-enter the observer. Register the
    // one-use answer first and never defer or retry the sensitive call.
    drop(session);
    // An input listener can select a username synchronously, including
    // during a partial fill. Clear any old shell copy before entering JS.
    state.private_selection.store(true, Ordering::Release);
    state.emit(WebEvent::Selection(String::new()));
    if host.execute_dev_tools_method(
        id,
        Some(&CefString::from("Runtime.callFunctionOn")),
        Some(&mut args),
    ) != id
    {
        let mut session = state.forms.lock().unwrap();
        if let Some(page) = &mut session.page
            && page.pending.as_ref().is_some_and(|c| c.ticket == ticket)
        {
            page.refuse(state, Reason::Partial);
        }
    }
}

fn arguments(object: &str, ticket: u64, values: Values) -> Option<DictionaryValue> {
    fn string(dict: &DictionaryValue, key: &str, text: &str) -> Option<()> {
        (dict.set_string(Some(&CefString::from(key)), Some(&CefString::from(text))) == 1)
            .then_some(())
    }
    let mut data = dictionary_value_create()?;
    for (role, value) in values {
        let key = match role {
            Role::Username => "Username",
            Role::CurrentPassword => "CurrentPassword",
            Role::NewPassword => "NewPassword",
            Role::Confirmation => "Confirmation",
            Role::Code => "Code",
        };
        // CefDictionaryValue copies this borrowed UTF-16 argument. Keep
        // the converted units in one allocation and erase our copy now.
        let text = std::str::from_utf8(value.expose()).ok()?;
        let mut units = zeroize::Zeroizing::new(Vec::with_capacity(text.len() + 1));
        units.extend(text.encode_utf16());
        units.push(0);
        let borrowed = CefString::from(sys::_cef_string_utf16_t {
            str_: units.as_mut_ptr(),
            length: units.len() - 1,
            dtor: None,
        });
        if data.set_string(Some(&CefString::from(key)), Some(&borrowed)) != 1 {
            return None;
        }
    }
    let mut first = dictionary_value_create()?;
    string(&first, "value", &ticket.to_string())?;
    let mut second = dictionary_value_create()?;
    let mut list = list_value_create()?;
    let params = dictionary_value_create()?;
    string(&params, "objectId", object)?;
    string(
        &params,
        "functionDeclaration",
        "function(ticket,values){return this.fill(ticket,values)}",
    )?;
    (second.set_dictionary(Some(&CefString::from("value")), Some(&mut data)) == 1
        && list.set_dictionary(0, Some(&mut first)) == 1
        && list.set_dictionary(1, Some(&mut second)) == 1
        && params.set_list(Some(&CefString::from("arguments")), Some(&mut list)) == 1
        && params.set_bool(Some(&CefString::from("returnByValue")), 1) == 1
        && params.set_bool(Some(&CefString::from("silent")), 1) == 1)
        .then_some(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_committed_secure_top_frame_can_receive_an_isolated_world() {
        let origin = "https://login.example.test:8443";
        let frame = json!({"id":"main","securityOrigin":origin,"secureContextType":"Secure"});
        assert_eq!(top_frame(&frame, origin), Some("main"));
        assert_eq!(top_frame(&frame, "https://login.example.test"), None);
        for (key, value) in [
            ("parentId", "another"),
            ("unreachableUrl", origin),
            ("securityOrigin", "null"),
            ("secureContextType", "InsecureScheme"),
            ("id", ""),
        ] {
            let mut changed = frame.clone();
            changed[key] = value.into();
            assert!(top_frame(&changed, origin).is_none());
        }
    }
}
