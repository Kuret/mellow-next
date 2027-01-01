//! Shared by WebKitGTK and WKWebView. Only native main-frame calls can
//! complete an operation. Reports never provide a URL, generation or ticket.

use mellow_surface::forms::{
    self, Capabilities, Command, Document, Event, FieldBox, Form, Reason, Role, Secret, Target,
    Values,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const WORLD: &str = "app.mellownext.signin";
const LIMIT: Duration = Duration::from_secs(60);
const HOLD: Duration = Duration::from_secs(120);
pub const MAX_REPORT: usize = 32768;

// Two views of the same URL can have identical form and policy IDs.
// Distinguish both tabs of a process and simultaneously live helpers.
fn next_session() -> Option<u64> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let id = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .ok()?;
    Some((u64::from(std::process::id()) << 32) | u64::from(id))
}

#[derive(PartialEq)]
pub struct Proof {
    stamp: u64,
    origin: String,
}

impl Proof {
    pub fn new(stamp: u64, url: &str) -> Option<Self> {
        let origin = mellow_surface::capture_origin(url)?;
        (stamp != 0 && origin.starts_with("https://")).then_some(Self { stamp, origin })
    }
}

pub struct Call {
    pub reply: Reply,
    pub body: String,
    meta: String,
    values: Values,
}

impl Call {
    pub fn arguments(&self) -> impl Iterator<Item = (&'static str, &str)> {
        std::iter::once(("mellowMeta", self.meta.as_str())).chain(self.values.iter().map(
            |(role, value)| {
                let key = match role {
                    Role::Username => "mellowUsername",
                    Role::CurrentPassword => "mellowCurrentPassword",
                    Role::NewPassword => "mellowNewPassword",
                    Role::Confirmation => "mellowConfirmation",
                    Role::Code => "mellowCode",
                };
                // Secret construction validates UTF-8.
                (key, std::str::from_utf8(value.expose()).unwrap_or_default())
            },
        ))
    }
}

pub struct Reply {
    session: u64,
    kind: Kind,
}

enum Kind {
    Ignore,
    Report,
    Prepare(u64),
    Fill(u64, Vec<Role>),
    Take(u64, Role),
}

#[derive(Default)]
pub struct Session {
    serial: u64,
    last_ticket: u64,
    watch: Option<Watch>,
    choice: Option<Choice>,
    sent: Option<u64>,
    last_offer: u64,
    offer: Option<Offer>,
    taking: Option<u64>,
    events: Vec<Event>,
}

struct Watch {
    proof: Proof,
    document: Document,
    reports: bool,
    submits: bool,
    ready: bool,
    revision: u64,
    /// The script may repeat the last revision once after a new address.
    renewed: bool,
    forms: Vec<Form>,
}

struct Choice {
    ticket: u64,
    target: Target,
    start: Instant,
    ready: bool,
    capture: bool,
}

/// A submitted login that is still inside its document. Only the script's
/// own number refers to it. The shell knows it by a ticket of this session.
struct Offer {
    ticket: u64,
    id: u64,
    role: Role,
    until: Instant,
}

impl Session {
    #[cfg(target_os = "macos")]
    pub fn expects_frame(&self, session: &str, proof: &Proof) -> bool {
        self.serial.to_string() == session
            && self
                .watch
                .as_ref()
                .is_some_and(|w| !w.ready && &w.proof == proof)
    }

    pub fn drain(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn call(&self, kind: Kind, mut meta: Value) -> Call {
        meta["session"] = json!(self.serial.to_string());
        Call {
            reply: Reply {
                session: self.serial,
                kind,
            },
            body: include_str!("sign_in_command.js").into(),
            meta: meta.to_string(),
            values: Vec::new(),
        }
    }

    pub fn stop(&mut self) -> Option<Call> {
        self.events.clear();
        self.sent = None;
        self.choice = None;
        self.offer = None;
        self.taking = None;
        self.watch.take()?;
        Some(self.call(Kind::Ignore, json!({"action":"stop"})))
    }

    /// The address changed inside the watched document. A watch for forms
    /// alone ends itself in the script. A watch that also waits for a
    /// submission stays, without the form it described for the old address:
    /// the script describes the document again, after the address is out.
    pub fn moved(&mut self, proof: Option<Proof>) -> Option<Call> {
        let watch = self.watch.as_mut()?;
        if !watch.reports || !watch.submits {
            return None;
        }
        if proof.as_ref() != Some(&watch.proof) {
            return self.stop();
        }
        if !watch.ready {
            return None;
        }
        watch.forms.clear();
        watch.renewed = true;
        self.events.retain(|e| {
            !matches!(
                e,
                Event::Forms { .. } | Event::Field(_) | Event::Prepared { .. }
            )
        });
        if let Some(choice) = self.choice.take() {
            self.refuse(choice.ticket, Reason::Stale);
        }
        Some(self.call(Kind::Ignore, json!({"action":"renew"})))
    }

    fn refuse(&mut self, ticket: u64, reason: Reason) {
        self.events.push(Event::Refused { ticket, reason });
    }

    fn current(&self, proof: Option<&Proof>, target: &Target) -> bool {
        self.watch.as_ref().is_some_and(|watch| {
            Some(&watch.proof) == proof
                && watch.document == target.document
                && watch.revision == target.revision
                && watch.forms.iter().any(|form| target.matches(form))
        })
    }

    pub fn command(&mut self, command: Command, proof: Option<Proof>) -> Option<Call> {
        if !command.valid() {
            return None;
        }
        match command {
            Command::Watch {
                forms,
                generation,
                submits,
            } => {
                let stop = self.stop();
                if !forms && !submits {
                    return stop;
                }
                let Some(proof) = proof else {
                    self.events
                        .push(Event::Capabilities(Capabilities::default()));
                    return stop;
                };
                self.serial = next_session()?;
                let document = Document {
                    generation,
                    top: self.serial,
                    frame: self.serial,
                    frame_id: 0,
                    origin: proof.origin.clone(),
                    top_origin: proof.origin.clone(),
                };
                let mut call = self.call(
                    Kind::Report,
                    json!({
                        "origin":proof.origin, "verifyFrame":cfg!(target_os="macos"),
                        "forms":forms, "submits":submits,
                    }),
                );
                call.body = [forms::script(), include_str!("sign_in.js")].concat();
                self.watch = Some(Watch {
                    proof,
                    document,
                    reports: forms,
                    submits,
                    ready: false,
                    revision: 0,
                    renewed: false,
                    forms: Vec::new(),
                });
                Some(call)
            }
            Command::Prepare { ticket, target } => self.prepare(ticket, target, proof, false),
            // Only notes the chosen form. Nothing is read before Take.
            Command::Capture { ticket, target } => self.prepare(ticket, target, proof, true),
            Command::Fill {
                ticket,
                target,
                values,
            } => {
                if !self.choice.take().is_some_and(|c| {
                    c.ready
                        && !c.capture
                        && c.ticket == ticket
                        && c.target == target
                        && c.start.elapsed() < LIMIT
                }) || !self.current(proof.as_ref(), &target)
                {
                    self.refuse(ticket, Reason::Stale);
                    return None;
                }
                let roles = target.roles();
                let mut call = self.call(
                    Kind::Fill(ticket, roles.clone()),
                    json!({
                        "action":"fill","ticket":ticket.to_string(),"roles":roles
                    }),
                );
                self.sent = Some(ticket);
                call.values = values;
                Some(call)
            }
            Command::Drop { ticket } => {
                if self.sent == Some(ticket) {
                    self.sent = None;
                }
                if self.taking == Some(ticket) {
                    self.taking = None;
                }
                self.events.retain(|event| match event {
                    Event::Prepared { ticket: id, .. }
                    | Event::Submitted { ticket: id, .. }
                    | Event::Values { ticket: id, .. }
                    | Event::Filled { ticket: id, .. }
                    | Event::Refused { ticket: id, .. } => *id != ticket,
                    _ => true,
                });
                if let Some(offer) = self.offer.take_if(|o| o.ticket == ticket) {
                    return Some(self.forget(&offer));
                }
                if self.choice.as_ref().is_some_and(|c| c.ticket == ticket) {
                    self.choice = None;
                    return Some(self.call(Kind::Ignore, json!({"action":"drop"})));
                }
                None
            }
            Command::Take { ticket }
                if self
                    .choice
                    .as_ref()
                    .is_some_and(|c| c.capture && c.ticket == ticket) =>
            {
                let choice = self.choice.take()?;
                let role = saved_role(&choice.target)?;
                if !choice.ready
                    || choice.start.elapsed() >= LIMIT
                    || !self.current(proof.as_ref(), &choice.target)
                {
                    self.refuse(ticket, Reason::Stale);
                    return Some(self.call(Kind::Ignore, json!({"action":"drop"})));
                }
                self.taking = Some(ticket);
                Some(self.call(
                    Kind::Take(ticket, role),
                    json!({"action":"capture","ticket":ticket.to_string()}),
                ))
            }
            Command::Take { ticket } => {
                let Some(offer) = self.offer.take_if(|o| o.ticket == ticket) else {
                    self.refuse(ticket, Reason::Stale);
                    return None;
                };
                if Instant::now() >= offer.until
                    || self.watch.as_ref().map(|w| &w.proof) != proof.as_ref()
                {
                    self.refuse(ticket, Reason::Stale);
                    return Some(self.forget(&offer));
                }
                self.taking = Some(ticket);
                Some(self.call(
                    Kind::Take(ticket, offer.role),
                    json!({"action":"take","offer":offer.id}),
                ))
            }
            Command::InspectUsername { ticket } => {
                self.refuse(ticket, Reason::Unsupported);
                None
            }
        }
    }

    fn prepare(
        &mut self,
        ticket: u64,
        target: Target,
        proof: Option<Proof>,
        capture: bool,
    ) -> Option<Call> {
        if self.sent.is_some()
            || ticket <= self.last_ticket
            || !self.current(proof.as_ref(), &target)
            || (capture && saved_role(&target).is_none())
        {
            self.refuse(ticket, Reason::Stale);
            return None;
        }
        self.last_ticket = ticket;
        if capture {
            self.offer = None;
        }
        let deadline =
            (SystemTime::now().duration_since(UNIX_EPOCH).ok()? + LIMIT).as_millis() as u64;
        let call = self.call(
            Kind::Prepare(ticket),
            json!({
                "action": "prepare", "ticket": ticket.to_string(),
                "target": target, "deadline": deadline
            }),
        );
        self.choice = Some(Choice {
            ticket,
            target,
            start: Instant::now(),
            ready: false,
            capture,
        });
        Some(call)
    }

    fn forget(&self, offer: &Offer) -> Call {
        self.call(Kind::Ignore, json!({"action":"drop","offer":offer.id}))
    }

    /// Any doubt about what the script sent ends the watch without a question.
    fn submitted(&mut self, raw: &str) -> Option<()> {
        let watch = self.watch.as_ref().filter(|w| w.ready && w.submits)?;
        let (id, left, revision, form) = parse_offer(raw)?;
        let source = Target {
            document: watch.document.clone(),
            revision,
            id: form.id,
            purpose: form.purpose,
            fields: form.fields,
        };
        let role = saved_role(&source)?;
        // The shell's own ticket for a manual save must stay unambiguous.
        let saving = self.choice.as_ref().is_some_and(|c| c.capture);
        if id == 0 || left.is_zero() || left > HOLD || saving {
            return None;
        }
        self.last_offer = self.last_offer.checked_add(1)?;
        let ticket = self.last_offer;
        self.offer = Some(Offer {
            ticket,
            id,
            role,
            until: Instant::now() + left,
        });
        self.events
            .retain(|e| !matches!(e, Event::Submitted { .. }));
        self.events.push(Event::Submitted { ticket, source });
        Some(())
    }

    pub fn complete(
        &mut self,
        reply: Reply,
        result: Option<&str>,
        proof: Option<Proof>,
    ) -> Option<Call> {
        if self.serial != reply.session || matches!(reply.kind, Kind::Ignore) {
            return None;
        }
        let watch = self.watch.as_mut()?;
        if proof.as_ref() != Some(&watch.proof) {
            let stop = self.stop();
            if let Kind::Take(ticket, _) = reply.kind {
                self.refuse(ticket, Reason::Stale);
            }
            return stop;
        }
        match reply.kind {
            Kind::Report if !watch.reports && !watch.ready && result == Some("Watching") => {
                watch.ready = true;
                self.events.push(Event::Capabilities(Capabilities {
                    submits: true,
                    ..Capabilities::default()
                }));
                return Some(self.call(Kind::Report, json!({"action":"read"})));
            }
            Kind::Report if result.is_some_and(|raw| raw.starts_with(r#"{"box":"#)) => {
                let Some(found) = result
                    .filter(|_| watch.reports && watch.ready)
                    .and_then(|raw| parse_box(raw, &watch.document))
                else {
                    let stop = self.stop();
                    self.events
                        .push(Event::Capabilities(Capabilities::default()));
                    return stop;
                };
                // A box for an older report, or for a field that lost focus,
                // only came late.
                if found.revision == watch.revision
                    && watch.forms.iter().any(|f| f.focused == Some(found.field))
                {
                    self.events.retain(|e| !matches!(e, Event::Field(_)));
                    self.events.push(Event::Field(found));
                }
                return Some(self.call(Kind::Report, json!({"action":"read"})));
            }
            Kind::Report if result.is_some_and(|raw| raw.starts_with(r#"{"offer":"#)) => {
                if result.and_then(|raw| self.submitted(raw)).is_none() {
                    let stop = self.stop();
                    self.events
                        .push(Event::Capabilities(Capabilities::default()));
                    return stop;
                }
                return Some(self.call(Kind::Report, json!({"action":"read"})));
            }
            Kind::Report => {
                let Some((revision, forms, overflow)) =
                    result.filter(|_| watch.reports).and_then(parse_report)
                else {
                    let stop = self.stop();
                    self.events
                        .push(Event::Capabilities(Capabilities::default()));
                    return stop;
                };
                let event = Event::Forms {
                    document: watch.document.clone(),
                    revision,
                    forms: forms.clone(),
                    overflow,
                };
                let repeated = revision == watch.revision && watch.renewed;
                if !event.valid() || (revision <= watch.revision && !repeated) {
                    return self.stop();
                }
                watch.renewed &= !repeated;
                if !watch.ready {
                    watch.ready = true;
                    self.events.push(Event::Capabilities(Capabilities {
                        fill: true,
                        capture: true,
                        submits: watch.submits,
                        ..Capabilities::default()
                    }));
                }
                watch.revision = revision;
                watch.forms = if overflow { Vec::new() } else { forms };
                self.choice = None;
                self.events.retain(|e| {
                    !matches!(
                        e,
                        Event::Forms { .. } | Event::Field(_) | Event::Prepared { .. }
                    )
                });
                self.events.push(event);
                return Some(self.call(Kind::Report, json!({"action":"read"})));
            }
            Kind::Prepare(ticket) => {
                let choice = self.choice.as_mut().filter(|c| c.ticket == ticket)?;
                if result == Some("Prepared") && choice.start.elapsed() < LIMIT {
                    choice.ready = true;
                    let target = choice.target.clone();
                    self.events.push(if choice.capture {
                        Event::Submitted {
                            ticket,
                            source: target,
                        }
                    } else {
                        Event::Prepared { ticket, target }
                    });
                } else {
                    self.choice = None;
                    self.refuse(ticket, Reason::Stale);
                }
            }
            Kind::Fill(ticket, _) if self.sent != Some(ticket) => return None,
            Kind::Fill(ticket, roles) => {
                self.sent = None;
                match result {
                    Some("Filled") => self.events.push(Event::Filled { ticket, roles }),
                    Some("Refused") => self.refuse(ticket, Reason::Unsafe),
                    _ => self.refuse(ticket, Reason::Partial),
                }
            }
            Kind::Take(ticket, role) => {
                // A cancelled request drops the login unread.
                self.taking.take_if(|t| *t == ticket)?;
                match result.and_then(|raw| login(raw, role)) {
                    Some(values) => self.events.push(Event::Values { ticket, values }),
                    None => self.refuse(ticket, Reason::Stale),
                }
            }
            Kind::Ignore => {}
        }
        None
    }
}

/// The password this form is about to set or use, if it can be saved.
fn saved_role(source: &Target) -> Option<Role> {
    let roles = source.save_source().then(|| source.roles())?;
    roles.into_iter().find(|role| *role != Role::Username)
}

/// The script's number, the time left, and the submitted form it came from.
fn parse_offer(raw: &str) -> Option<(u64, Duration, u64, Form)> {
    let mut data: Value = serde_json::from_str(raw).ok()?;
    let offer = data.get_mut("offer")?.as_object_mut()?;
    let mut source = offer.remove("source")?;
    let id = offer.remove("id")?.as_u64()?;
    let left = Duration::from_millis(offer.remove("remaining")?.as_u64()?);
    let revision = source.as_object_mut()?.remove("revision")?.as_u64()?;
    // Form refuses an unknown key, such as a value.
    let form = serde_json::from_value(source).ok()?;
    offer.is_empty().then_some((id, left, revision, form))
}

fn login(raw: &str, role: Role) -> Option<Values> {
    let (username, password) = raw.split_once('\n')?;
    if username.is_empty() || password.is_empty() || password.contains('\n') {
        return None;
    }
    let secret = |text: &str| Secret::new(text.as_bytes().to_vec()).ok();
    Some(vec![
        (Role::Username, secret(username)?),
        (role, secret(password)?),
    ])
}

/// Exactly the integers of a box. The document is the one this session
/// verified, never one the script names.
fn parse_box(raw: &str, document: &Document) -> Option<FieldBox> {
    if raw.len() > 512 {
        return None;
    }
    let mut data: Value = serde_json::from_str(raw).ok()?;
    let outer = data.as_object_mut().filter(|o| o.len() == 1)?;
    let found = outer.get_mut("box")?.as_object_mut()?;
    let mut next = |key: &str| found.remove(key)?.as_i64();
    let placed = FieldBox {
        document: document.clone(),
        revision: next("revision")?.try_into().ok()?,
        field: next("field")?.try_into().ok()?,
        x: next("x")?.try_into().ok()?,
        y: next("y")?.try_into().ok()?,
        width: next("width")?.try_into().ok()?,
        height: next("height")?.try_into().ok()?,
        view_width: next("view_width")?.try_into().ok()?,
        view_height: next("view_height")?.try_into().ok()?,
    };
    (found.is_empty() && placed.valid()).then_some(placed)
}

fn parse_report(raw: &str) -> Option<(u64, Vec<Form>, bool)> {
    if raw.len() > MAX_REPORT {
        return None;
    }
    let mut report: Value = serde_json::from_str(raw).ok()?;
    if report.as_object()?.len() != 3 {
        return None;
    }
    Some((
        report["revision"].as_u64()?,
        serde_json::from_value(report["forms"].take()).ok()?,
        report["overflow"].as_bool()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::forms::{Field, Purpose};

    fn proof() -> Proof {
        Proof::new(1, "https://login.test:8443/path").unwrap()
    }

    fn watching() -> (Session, Target) {
        let mut s = Session::default();
        let watch = s
            .command(
                Command::Watch {
                    forms: true,
                    submits: false,
                    generation: 7,
                },
                Some(proof()),
            )
            .unwrap();
        let form = Form {
            id: 2,
            purpose: Purpose::Username,
            focused: Some(1),
            fields: vec![Field {
                id: 1,
                role: Role::Username,
                min: None,
                max: None,
                patterned: false,
            }],
        };
        let report = json!({"revision":1, "forms":[form], "overflow":false}).to_string();
        s.complete(watch.reply, Some(&report), Some(proof()));
        let Event::Forms { document, .. } = s.drain().pop().unwrap() else {
            panic!()
        };
        let target = Target {
            document,
            revision: 1,
            id: 2,
            purpose: form.purpose,
            fields: form.fields,
        };
        (s, target)
    }

    fn prepared() -> (Session, Target) {
        let (mut s, target) = watching();
        let call = s
            .command(
                Command::Prepare {
                    ticket: 8,
                    target: target.clone(),
                },
                Some(proof()),
            )
            .unwrap();
        s.complete(call.reply, Some("Prepared"), Some(proof()));
        assert!(matches!(
            s.drain().as_slice(),
            [Event::Prepared { ticket: 8, .. }]
        ));
        (s, target)
    }

    fn fill(target: Target) -> Command {
        Command::Fill {
            ticket: 8,
            target,
            values: vec![(Role::Username, Secret::new(b"fixture".to_vec()).unwrap())],
        }
    }

    #[test]
    fn native_document_and_exact_port_must_survive_approval() {
        assert!(Proof::new(0, "https://login.test").is_none());
        assert!(Proof::new(1, "http://localhost").is_none());
        assert!(Proof::new(1, "https://wrong@login.test").is_none());
        for changed in [
            None,
            Proof::new(2, "https://login.test:8443/path"),
            Proof::new(1, "https://login.test"),
        ] {
            let (mut s, target) = prepared();
            assert!(s.command(fill(target), changed).is_none());
            assert!(!s.drain().iter().any(|e| matches!(e, Event::Filled { .. })));
        }
    }

    #[test]
    fn choice_expires_and_is_consumed_at_dispatch() {
        let (mut s, target) = prepared();
        s.choice.as_mut().unwrap().start -= LIMIT;
        assert!(s.command(fill(target), Some(proof())).is_none());
        let (mut s, target) = prepared();
        let call = s.command(fill(target.clone()), Some(proof())).unwrap();
        assert!(!call.meta.contains("fixture"));
        assert!(!call.body.contains("fixture"));
        s.complete(call.reply, Some("Partial"), Some(proof()));
        assert!(matches!(
            s.drain().as_slice(),
            [Event::Refused {
                ticket: 8,
                reason: Reason::Partial
            }]
        ));
        assert!(s.command(fill(target.clone()), Some(proof())).is_none());
        assert!(
            s.command(Command::Prepare { ticket: 8, target }, Some(proof()))
                .is_none()
        );
    }

    #[test]
    fn identical_panes_cannot_prepare_each_others_targets() {
        let (_, other) = watching();
        let (mut pane, here) = watching();
        assert_ne!(other.document.top, here.document.top);
        assert!(
            pane.command(
                Command::Prepare {
                    ticket: 1,
                    target: other
                },
                Some(proof())
            )
            .is_none()
        );
    }

    #[test]
    fn cancellation_discards_an_in_flight_result() {
        let (mut s, target) = prepared();
        let call = s.command(fill(target), Some(proof())).unwrap();
        s.command(Command::Drop { ticket: 8 }, None);
        s.complete(call.reply, Some("Filled"), Some(proof()));
        assert!(s.drain().is_empty());
    }

    #[test]
    fn stale_reports_and_prepare_callbacks_do_not_restore_a_ticket() {
        let (mut s, target) = watching();
        let call = s
            .command(
                Command::Prepare {
                    ticket: 8,
                    target: target.clone(),
                },
                Some(proof()),
            )
            .unwrap();
        s.command(Command::Drop { ticket: 8 }, None);
        s.complete(call.reply, Some("Prepared"), Some(proof()));
        assert!(s.drain().is_empty());
        assert!(s.command(fill(target.clone()), Some(proof())).is_none());
        s.drain();
        let old = s
            .command(
                Command::Watch {
                    generation: 10,
                    forms: true,
                    submits: false,
                },
                Some(proof()),
            )
            .unwrap();
        s.command(
            Command::Watch {
                generation: 11,
                forms: false,
                submits: false,
            },
            None,
        );
        s.complete(
            old.reply,
            Some(r#"{"revision":1,"forms":[],"overflow":false}"#),
            Some(proof()),
        );
        assert!(s.drain().is_empty());
        assert!(
            s.command(Command::Capture { ticket: 9, target }, Some(proof()))
                .is_none()
        );
        assert!(matches!(
            s.drain().as_slice(),
            [Event::Refused {
                reason: Reason::Stale,
                ..
            }]
        ));
    }

    /// A chosen sign-in form, as the chooser reports it.
    fn manual() -> (Session, Target) {
        let mut s = Session::default();
        let watch = Command::Watch {
            forms: true,
            submits: false,
            generation: 7,
        };
        let watch = s.command(watch, Some(proof())).unwrap();
        let mut form = notice(5)["offer"]["source"].take();
        form.as_object_mut().unwrap().remove("revision");
        form["focused"] = json!(3);
        let report = json!({"revision":4,"forms":[form],"overflow":false}).to_string();
        s.complete(watch.reply, Some(&report), Some(proof()));
        let mut events = s.drain();
        assert!(matches!(
            events[0],
            Event::Capabilities(Capabilities {
                fill: true,
                capture: true,
                submits: false,
                frames: false
            })
        ));
        let Some(Event::Forms {
            document,
            revision,
            mut forms,
            ..
        }) = events.pop()
        else {
            panic!()
        };
        let form = forms.pop().unwrap();
        let target = Target {
            document,
            revision,
            id: form.id,
            purpose: form.purpose,
            fields: form.fields,
        };
        (s, target)
    }

    #[test]
    fn a_manual_save_reads_the_chosen_form_only_on_take() {
        let (mut s, target) = manual();
        let command = Command::Capture {
            ticket: 8,
            target: target.clone(),
        };
        let note = s.command(command, Some(proof())).unwrap();
        assert!(note.meta.contains(r#""action":"prepare""#));
        // Not before the script has confirmed the form.
        s.complete(note.reply, Some("Prepared"), Some(proof()));
        let events = s.drain();
        assert!(
            matches!(events.as_slice(), [Event::Submitted { ticket: 8, source }] if *source == target)
        );
        let take = s
            .command(Command::Take { ticket: 8 }, Some(proof()))
            .unwrap();
        assert!(take.meta.contains(r#""action":"capture""#));
        s.complete(take.reply, Some("fixture-user\nfixture"), Some(proof()));
        assert!(matches!(
            s.drain().as_slice(),
            [Event::Values { ticket: 8, .. }]
        ));
        assert!(
            s.command(Command::Take { ticket: 8 }, Some(proof()))
                .is_none()
        );
        assert!(refused(&mut s, 8));
    }

    #[test]
    fn a_manual_save_cannot_fill_outlive_its_page_or_take_another_role() {
        let capture = |target: &Target| Command::Capture {
            ticket: 8,
            target: target.clone(),
        };
        for end in 0..4 {
            let (mut s, target) = manual();
            let note = s.command(capture(&target), Some(proof())).unwrap();
            if end == 0 {
                s.command(Command::Take { ticket: 8 }, Some(proof()));
                assert!(refused(&mut s, 8));
                continue;
            }
            s.complete(note.reply, Some("Prepared"), Some(proof()));
            s.drain();
            match end {
                1 => s.choice.as_mut().unwrap().start -= LIMIT,
                2 => {
                    let values = target
                        .roles()
                        .into_iter()
                        .map(|role| (role, Secret::new(b"fixture".to_vec()).unwrap()))
                        .collect();
                    let fill = Command::Fill {
                        ticket: 8,
                        target,
                        values,
                    };
                    assert!(s.command(fill, Some(proof())).is_none());
                    assert!(refused(&mut s, 8));
                }
                _ => {
                    s.command(Command::Take { ticket: 8 }, None);
                    assert!(refused(&mut s, 8));
                }
            }
            s.command(Command::Take { ticket: 8 }, Some(proof()));
            assert!(refused(&mut s, 8));
        }
        let (mut s, mut target) = manual();
        target.fields.pop();
        assert!(s.command(capture(&target), Some(proof())).is_none());
        let (mut s, target) = watching();
        assert!(s.command(capture(&target), Some(proof())).is_none());
    }

    fn questions(forms: bool) -> Command {
        Command::Watch {
            forms,
            submits: true,
            generation: 7,
        }
    }

    fn notice(id: u64) -> Value {
        let field = |id, role| json!({"id":id,"role":role,"min":null,"max":null,"patterned":false});
        json!({"offer":{"id":id,"remaining":90000,"source":{
            "revision":4,"id":2,"purpose":"SignIn",
            "fields":[field(1, "Username"), field(3, "CurrentPassword")]
        }}})
    }

    /// Returns the outstanding read after one offer.
    fn offered(s: &mut Session) -> (Call, u64) {
        let watch = s.command(questions(false), Some(proof())).unwrap();
        let read = s
            .complete(watch.reply, Some("Watching"), Some(proof()))
            .unwrap();
        let events = s.drain();
        assert!(matches!(
            events.as_slice(),
            [Event::Capabilities(Capabilities {
                fill: false,
                capture: false,
                submits: true,
                frames: false
            })]
        ));
        let read = s
            .complete(read.reply, Some(&notice(5).to_string()), Some(proof()))
            .unwrap();
        let events = s.drain();
        let [Event::Submitted { ticket, source }] = events.as_slice() else {
            panic!()
        };
        assert!(source.valid() && source.document.top_level());
        assert_eq!(source.document.generation, 7);
        assert_eq!(source.document.origin, "https://login.test:8443");
        (read, *ticket)
    }

    fn refused(s: &mut Session, expected: u64) -> bool {
        matches!(s.drain().as_slice(), [Event::Refused { ticket, reason: Reason::Stale }] if *ticket == expected)
    }

    #[test]
    fn a_submitted_login_is_taken_once_with_its_own_ticket() {
        let mut s = Session::default();
        let (_, ticket) = offered(&mut s);
        assert!(
            s.command(Command::Take { ticket: ticket + 1 }, Some(proof()))
                .is_none()
        );
        assert!(refused(&mut s, ticket + 1));
        let take = s.command(Command::Take { ticket }, Some(proof())).unwrap();
        s.complete(take.reply, Some("fixture-user\nfixture"), Some(proof()));
        let events = s.drain();
        let [Event::Values { ticket: id, values }] = events.as_slice() else {
            panic!()
        };
        assert!(*id == ticket && events[0].valid());
        assert!(values[1].0 == Role::CurrentPassword && values[1].1.expose() == b"fixture");
        assert!(s.command(Command::Take { ticket }, Some(proof())).is_none());
        assert!(refused(&mut s, ticket));
    }

    #[test]
    fn a_submitted_login_stays_with_its_document_and_deadline() {
        for changed in [None, Proof::new(2, "https://login.test:8443")] {
            let mut s = Session::default();
            let (_, ticket) = offered(&mut s);
            let drop = s.command(Command::Take { ticket }, changed).unwrap();
            assert!(drop.meta.contains(r#""action":"drop""#));
            assert!(refused(&mut s, ticket));
        }
        let mut s = Session::default();
        let (_, ticket) = offered(&mut s);
        s.offer.as_mut().unwrap().until = Instant::now();
        s.command(Command::Take { ticket }, Some(proof()));
        assert!(refused(&mut s, ticket));
        // The document changes while the script answers.
        let (_, ticket) = offered(&mut s);
        let take = s.command(Command::Take { ticket }, Some(proof())).unwrap();
        s.complete(take.reply, Some("fixture\nfixture"), None);
        assert!(refused(&mut s, ticket));
    }

    #[test]
    fn a_cancelled_or_replaced_login_never_arrives() {
        let mut s = Session::default();
        let (read, first) = offered(&mut s);
        s.complete(read.reply, Some(&notice(6).to_string()), Some(proof()));
        let events = s.drain();
        let [Event::Submitted { ticket, .. }] = events.as_slice() else {
            panic!()
        };
        let ticket = *ticket;
        assert!(ticket > first);
        assert!(
            s.command(Command::Take { ticket: first }, Some(proof()))
                .is_none()
        );
        assert!(refused(&mut s, first));
        let take = s.command(Command::Take { ticket }, Some(proof())).unwrap();
        s.command(Command::Drop { ticket }, None);
        s.complete(take.reply, Some("fixture\nfixture"), Some(proof()));
        assert!(s.drain().is_empty());
        // A new watch never reuses a ticket or accepts an old answer.
        let (read, next) = offered(&mut s);
        assert!(next > ticket);
        let again = s.command(questions(false), Some(proof())).unwrap();
        assert!(
            s.complete(read.reply, Some(&notice(7).to_string()), Some(proof()))
                .is_none()
        );
        assert!(s.drain().is_empty());
        drop(again);
        assert!(s.command(Command::Drop { ticket: next }, None).is_none());
    }

    #[test]
    fn an_unexpected_offer_ends_the_watch_without_a_question() {
        let mut wrong = vec![notice(0)];
        for (key, value) in [
            ("/offer/remaining", json!(0)),
            ("/offer/remaining", json!(120001)),
            ("/offer/source/purpose", json!("Code")),
            ("/offer/source/purpose", json!("NewAccount")),
            ("/offer/value", json!("fixture")),
            ("/offer/source/revision", json!(0)),
            ("/offer/source/fields/0/role", json!("Code")),
            ("/offer/source/fields/0/value", json!("fixture")),
        ] {
            let mut data = notice(5);
            let (parent, name) = key.rsplit_once('/').unwrap();
            data.pointer_mut(parent).unwrap()[name] = value;
            wrong.push(data);
        }
        for data in wrong {
            let mut s = Session::default();
            let (read, _) = offered(&mut s);
            let stop = s.complete(read.reply, Some(&data.to_string()), Some(proof()));
            assert!(stop.unwrap().meta.contains(r#""action":"stop""#));
            assert!(matches!(
                s.drain().as_slice(),
                [Event::Capabilities(Capabilities { submits: false, .. })]
            ));
        }
        // A chooser without the option never accepts an offer.
        let (mut s, _) = watching();
        let read = s.call(Kind::Report, json!({}));
        s.complete(read.reply, Some(&notice(5).to_string()), Some(proof()));
        assert!(
            !s.drain()
                .iter()
                .any(|e| matches!(e, Event::Submitted { .. }))
        );
    }

    #[test]
    fn a_login_answer_must_have_exactly_two_values() {
        for raw in [
            "Refused",
            "fixture",
            "\nfixture",
            "fixture\n",
            "a\nb\nc",
            "a\nb\0",
        ] {
            assert!(login(raw, Role::CurrentPassword).is_none());
        }
    }

    /// A watch for forms after its first report, with the outstanding read.
    fn observing(submits: bool) -> (Session, Call, Target, String) {
        let mut s = Session::default();
        let command = Command::Watch {
            forms: true,
            submits,
            generation: 7,
        };
        let watch = s.command(command, Some(proof())).unwrap();
        let form = Form {
            id: 2,
            purpose: Purpose::SignIn,
            focused: Some(1),
            fields: [(1, Role::Username), (3, Role::CurrentPassword)]
                .map(|(id, role)| Field {
                    id,
                    role,
                    min: None,
                    max: None,
                    patterned: false,
                })
                .into(),
        };
        let report = json!({"revision":1, "forms":[form], "overflow":false}).to_string();
        let read = s
            .complete(watch.reply, Some(&report), Some(proof()))
            .unwrap();
        let events = s.drain();
        let [Event::Capabilities(_), Event::Forms { document, .. }] = events.as_slice() else {
            panic!()
        };
        let target = Target {
            document: document.clone(),
            revision: 1,
            id: 2,
            purpose: form.purpose,
            fields: form.fields,
        };
        (s, read, target, report)
    }

    fn placed(revision: u64, field: u64) -> Value {
        json!({"box":{
            "revision":revision,"field":field,"x":-4,"y":12,"width":240,"height":32,
            "view_width":1280,"view_height":720
        }})
    }

    fn place(s: &mut Session, read: Call, found: &Value) -> Option<Call> {
        s.complete(read.reply, Some(&found.to_string()), Some(proof()))
    }

    #[test]
    fn a_box_reaches_the_shell_only_for_the_focused_field_of_the_latest_report() {
        let (mut s, read, target, _) = observing(false);
        let read = place(&mut s, read, &placed(1, 1)).unwrap();
        let events = s.drain();
        let [Event::Field(found)] = events.as_slice() else {
            panic!()
        };
        assert!(found.valid() && found.document == target.document);
        assert_eq!((found.revision, found.field), (1, 1));
        assert_eq!(
            (found.x, found.y, found.width, found.height),
            (-4, 12, 240, 32)
        );
        assert_eq!((found.view_width, found.view_height), (1280, 720));
        // A box that came late is dropped, and the watch goes on.
        let read = place(&mut s, read, &placed(2, 1)).unwrap();
        let read = place(&mut s, read, &placed(1, 3)).unwrap();
        assert!(read.meta.contains(r#""action":"read""#));
        assert!(s.drain().is_empty() && s.watch.is_some());
    }

    #[test]
    fn a_box_with_anything_but_its_own_integers_ends_the_watch() {
        let edits: [fn(&mut Value); 10] = [
            |b| b["box"]["value"] = "fixture".into(),
            |b| b["box"]["document"] = json!({"origin":"https://other.test"}),
            |b| b["revision"] = 1.into(),
            |b| b["box"]["x"] = 1.5.into(),
            |b| b["box"]["y"] = "12".into(),
            |b| b["box"]["width"] = 0.into(),
            |b| b["box"]["view_height"] = 16385.into(),
            |b| b["box"]["field"] = (-1).into(),
            |b| b["box"]["x"] = ((1 << 20) + 1).into(),
            |b| {
                b["box"].as_object_mut().unwrap().remove("height");
            },
        ];
        for edit in edits {
            let (mut s, read, ..) = observing(true);
            let mut found = placed(1, 1);
            edit(&mut found);
            assert!(place(&mut s, read, &found).is_some());
            assert!(matches!(s.drain().as_slice(), [Event::Capabilities(c)] if !c.submits));
            assert!(s.watch.is_none());
        }
        // Nobody asked a watch for submissions alone where a field is.
        let mut s = Session::default();
        let (read, _) = offered(&mut s);
        s.drain();
        place(&mut s, read, &placed(4, 1));
        assert!(s.watch.is_none());
        assert!(matches!(s.drain().as_slice(), [Event::Capabilities(c)] if !c.submits));
    }

    #[test]
    fn a_combined_watch_outlives_an_address_change_without_its_old_form() {
        let (mut s, read, target, report) = observing(true);
        let read = s
            .complete(read.reply, Some(&notice(5).to_string()), Some(proof()))
            .unwrap();
        let events = s.drain();
        let [Event::Submitted { ticket, .. }] = events.as_slice() else {
            panic!()
        };
        let prepare = |ticket| Command::Prepare {
            ticket,
            target: target.clone(),
        };
        let call = s.command(prepare(8), Some(proof())).unwrap();
        s.complete(call.reply, Some("Prepared"), Some(proof()));
        s.drain();

        let renew = s.moved(Some(proof())).unwrap();
        assert!(renew.meta.contains(r#""action":"renew""#));
        assert!(refused(&mut s, 8));
        assert!(
            s.complete(renew.reply, Some("Renewed"), Some(proof()))
                .is_none()
        );
        // Neither the chosen field nor the old report serves the new address.
        assert!(s.command(fill(target.clone()), Some(proof())).is_none());
        assert!(s.command(prepare(9), Some(proof())).is_none());
        s.drain();
        let read = place(&mut s, read, &placed(1, 1)).unwrap();
        assert!(s.drain().is_empty());

        // The script may describe the same document under the same revision.
        let read = s
            .complete(read.reply, Some(&report), Some(proof()))
            .unwrap();
        assert!(matches!(
            s.drain().as_slice(),
            [Event::Forms { revision: 1, .. }]
        ));
        let read = place(&mut s, read, &placed(1, 1)).unwrap();
        assert!(matches!(s.drain().as_slice(), [Event::Field(_)]));
        assert!(s.command(prepare(10), Some(proof())).is_some());
        assert!(
            s.command(Command::Take { ticket: *ticket }, Some(proof()))
                .is_some()
        );
        // Only once. Another repeat is not an answer to anything.
        assert!(
            s.complete(read.reply, Some(&report), Some(proof()))
                .is_some()
        );
        assert!(s.watch.is_none());
    }

    #[test]
    fn only_a_verified_combined_watch_is_renewed() {
        for submits in [false, true] {
            let (mut s, ..) = observing(submits);
            if !submits {
                assert!(s.moved(Some(proof())).is_none() && s.watch.is_some());
                continue;
            }
            for other in [
                None,
                Proof::new(2, "https://login.test:8443/"),
                Proof::new(1, "https://login.test/"),
            ] {
                let (mut s, read, ..) = observing(true);
                let stop = s.moved(other).unwrap();
                assert!(stop.meta.contains(r#""action":"stop""#));
                assert!(s.watch.is_none());
                assert!(place(&mut s, read, &placed(1, 1)).is_none());
                assert!(s.drain().is_empty());
            }
            assert!(s.moved(Some(proof())).is_some());
        }
        let mut s = Session::default();
        assert!(s.moved(Some(proof())).is_none());
        offered(&mut s);
        assert!(s.moved(Some(proof())).is_none() && s.watch.is_some());
        // Before the first report there is nothing to describe again.
        let mut s = Session::default();
        s.command(questions(true), Some(proof())).unwrap();
        assert!(s.moved(Some(proof())).is_none() && s.watch.is_some());
    }
}
