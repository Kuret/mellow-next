//! Shared by WebKitGTK and WKWebView. Only native main-frame calls can
//! complete an operation. Reports never provide a URL, generation or ticket.

use mellow_surface::forms::{
    self, Capabilities, Command, Document, Event, Form, Reason, Role, Target, Values,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const WORLD: &str = "app.mellownext.signin";
const LIMIT: Duration = Duration::from_secs(60);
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
}

#[derive(Default)]
pub struct Session {
    serial: u64,
    last_ticket: u64,
    watch: Option<Watch>,
    choice: Option<Choice>,
    sent: Option<u64>,
    events: Vec<Event>,
}

struct Watch {
    proof: Proof,
    document: Document,
    revision: u64,
    forms: Vec<Form>,
}

struct Choice {
    ticket: u64,
    target: Target,
    start: Instant,
    ready: bool,
}

impl Session {
    #[cfg(target_os = "macos")]
    pub fn expects_frame(&self, session: &str, proof: &Proof) -> bool {
        self.serial.to_string() == session
            && self
                .watch
                .as_ref()
                .is_some_and(|w| w.revision == 0 && &w.proof == proof)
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
        self.watch.take()?;
        Some(self.call(Kind::Ignore, json!({"action":"stop"})))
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
                if !forms {
                    if submits {
                        self.events
                            .push(Event::Capabilities(Capabilities::default()));
                    }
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
                    }),
                );
                call.body = [forms::script(), include_str!("sign_in.js")].concat();
                self.watch = Some(Watch {
                    proof,
                    document,
                    revision: 0,
                    forms: Vec::new(),
                });
                Some(call)
            }
            Command::Prepare { ticket, target } => {
                if self.sent.is_some()
                    || ticket <= self.last_ticket
                    || !self.current(proof.as_ref(), &target)
                {
                    self.refuse(ticket, Reason::Stale);
                    return None;
                }
                self.last_ticket = ticket;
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
                });
                Some(call)
            }
            Command::Fill {
                ticket,
                target,
                values,
            } => {
                if !self.choice.take().is_some_and(|c| {
                    c.ready && c.ticket == ticket && c.target == target && c.start.elapsed() < LIMIT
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
                self.events.retain(|event| match event {
                    Event::Prepared { ticket: id, .. }
                    | Event::Filled { ticket: id, .. }
                    | Event::Refused { ticket: id, .. } => *id != ticket,
                    _ => true,
                });
                if self.choice.as_ref().is_some_and(|c| c.ticket == ticket) {
                    self.choice = None;
                    return Some(self.call(Kind::Ignore, json!({"action":"drop"})));
                }
                None
            }
            Command::Capture { ticket, .. }
            | Command::InspectUsername { ticket }
            | Command::Take { ticket } => {
                self.refuse(ticket, Reason::Unsupported);
                None
            }
        }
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
            return self.stop();
        }
        match reply.kind {
            Kind::Report => {
                let Some((revision, forms, overflow)) = result.and_then(parse_report) else {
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
                if !event.valid() || revision <= watch.revision {
                    return self.stop();
                }
                if watch.revision == 0 {
                    self.events.push(Event::Capabilities(Capabilities {
                        fill: true,
                        ..Capabilities::default()
                    }));
                }
                watch.revision = revision;
                watch.forms = if overflow { Vec::new() } else { forms };
                self.choice = None;
                self.events
                    .retain(|e| !matches!(e, Event::Forms { .. } | Event::Prepared { .. }));
                self.events.push(event);
                return Some(self.call(Kind::Report, json!({"action":"read"})));
            }
            Kind::Prepare(ticket) => {
                let choice = self.choice.as_mut().filter(|c| c.ticket == ticket)?;
                if result == Some("Prepared") && choice.start.elapsed() < LIMIT {
                    choice.ready = true;
                    self.events.push(Event::Prepared {
                        ticket,
                        target: choice.target.clone(),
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
            Kind::Ignore => {}
        }
        None
    }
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
    use mellow_surface::forms::{Field, Purpose, Secret};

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
                reason: Reason::Unsupported,
                ..
            }]
        ));
    }
}
