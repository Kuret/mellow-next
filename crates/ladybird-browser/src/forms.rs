//! Sign-in for a runtime that recognizes the form and binds the write itself.
//!
//! Ladybird runs every script of an automation client in the page's own
//! world, and sends keys to whatever has focus when they arrive. So nothing
//! here reads a page, runs a script or types. A runtime with Mellow's patch
//! reports the focused sign-in form from inside the browser, and writes only
//! after it recognized exactly that form again, in the task that edits. A
//! stock runtime can do neither, and every request for it is refused.
use anyhow::{Result, ensure};
use mellow_surface::forms::{
    Capabilities, Command, Document, Event, Field, Form, Purpose, Reason, Role, Target,
};
use serde_json::Value;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The bound write this adapter knows. Another version is treated as stock.
pub const VERSION: u64 = 1;
const HEAD: usize = 6;
const MAX_FIELDS: usize = 32;
const TICKET: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);

/// What the browser reported: its own record of the origin, and the numbers
/// that a write has to repeat. It holds no field value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    origin: String,
    /// Document (two numbers), revision, form, purpose, focused field, then
    /// a node and a role for every field.
    numbers: Vec<u64>,
}

fn role(number: u64) -> Option<Role> {
    Some(match number {
        0 => Role::Username,
        1 => Role::CurrentPassword,
        2 => Role::NewPassword,
        3 => Role::Confirmation,
        4 => Role::Code,
        _ => return None,
    })
}

fn purpose(number: u64) -> Option<Purpose> {
    Some(match number {
        0 => Purpose::SignIn,
        1 => Purpose::Username,
        2 => Purpose::CurrentPassword,
        3 => Purpose::NewAccount,
        4 => Purpose::Change,
        5 => Purpose::Code,
        _ => return None,
    })
}

impl Seen {
    /// None for a page without a sign-in form that the browser vouches for.
    pub fn parse(data: &Value) -> Option<Self> {
        if data["mellow"].as_u64() != Some(VERSION) {
            return None;
        }
        let origin = data["origin"].as_str()?;
        let numbers = data["target"]
            .as_array()?
            .iter()
            .map(Value::as_u64)
            .collect::<Option<Vec<_>>>()?;
        let count = numbers.len().checked_sub(HEAD)? / 2;
        let seen = Self {
            origin: origin.to_owned(),
            numbers,
        };
        let valid = seen.numbers.len() == HEAD + 2 * count
            && (1..=MAX_FIELDS).contains(&count)
            && seen.numbers[2..4].iter().all(|n| *n != 0)
            && purpose(seen.numbers[4]).is_some()
            && seen.fields().all(|(id, role)| id != 0 && role.is_some())
            && seen.fields().any(|(id, _)| id == seen.numbers[5]);
        valid.then_some(seen)
    }

    fn fields(&self) -> impl Iterator<Item = (u64, Option<Role>)> + '_ {
        self.numbers[HEAD..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (pair[0], role(pair[1])))
    }

    fn form(&self) -> Option<Form> {
        Some(Form {
            id: self.numbers[3],
            purpose: purpose(self.numbers[4])?,
            fields: self
                .fields()
                .map(|(id, role)| {
                    Some(Field {
                        id,
                        role: role?,
                        min: None,
                        max: None,
                        patterned: false,
                    })
                })
                .collect::<Option<_>>()?,
            focused: Some(self.numbers[5]),
        })
    }

    /// The request for one bound write. `values` has one entry for every
    /// field of the form, empty for a field to leave alone.
    pub fn request(&self, window: &str, values: &[&[u8]]) -> Result<Zeroizing<Vec<u8>>> {
        ensure!(values.len() == self.fields().count());
        let mut out = Zeroizing::new(Vec::with_capacity(
            16 + window.len()
                + self.origin.len()
                + 8 * self.numbers.len()
                + values.iter().map(|v| 4 + v.len()).sum::<usize>(),
        ));
        crate::ipc::string(&mut out, window)?;
        crate::ipc::string(&mut out, &self.origin)?;
        out.extend_from_slice(&u32::try_from(self.numbers.len())?.to_le_bytes());
        for number in &self.numbers {
            out.extend_from_slice(&number.to_le_bytes());
        }
        out.extend_from_slice(&u32::try_from(values.len())?.to_le_bytes());
        for value in values {
            out.extend_from_slice(&u32::try_from(value.len())?.to_le_bytes());
            out.extend_from_slice(value);
        }
        Ok(out)
    }
}

/// What the runtime said about a write. It never says what it wrote.
pub fn outcome(data: &Value, wanted: u64) -> Result<(), Reason> {
    if data["mellow"].as_u64() != Some(VERSION) {
        return Err(Reason::Partial);
    }
    match (data["outcome"].as_u64(), data["written"].as_u64()) {
        (Some(0), Some(written)) if written == wanted => Ok(()),
        (Some(1), Some(0)) => Err(Reason::Stale),
        (Some(2), Some(0)) => Err(Reason::Unsafe),
        (Some(3), Some(0)) => Err(Reason::Unsupported),
        // Also an answer that makes no sense. Something may be written.
        _ => Err(Reason::Partial),
    }
}

/// The browser behind a view, for as long as one request takes.
pub trait Runtime {
    /// Whether it has the bound write at all, and this view may use it. A
    /// pane of a linked comparison never may.
    fn native(&self) -> bool;
    fn sign_in(&mut self) -> Result<Option<Seen>>;
    /// `Err` only if the browser itself is gone or doesn't answer.
    fn fill(&mut self, seen: &Seen, values: &[&[u8]]) -> Result<Result<(), Reason>>;
}

struct Prepared {
    ticket: u64,
    target: Target,
    seen: Seen,
    at: Instant,
}

type Report = (Document, u64, Vec<Form>);

/// The private sign-in state of one view.
pub struct SignIn {
    generation: Option<u64>,
    /// The browser's document, and the number the shell knows it by.
    document: Option<((u64, u64), u64)>,
    documents: u64,
    reported: Option<Report>,
    prepared: Option<Prepared>,
    last_ticket: u64,
    next: Instant,
}

impl Default for SignIn {
    fn default() -> Self {
        Self {
            generation: None,
            document: None,
            documents: 0,
            reported: None,
            prepared: None,
            last_ticket: 0,
            next: Instant::now(),
        }
    }
}

impl SignIn {
    /// Focus left, the tab was hidden or the page changed. A prepared
    /// write needs a new request from the owner.
    pub fn interrupt(&mut self) {
        self.prepared = None;
        self.next = Instant::now();
    }

    fn describe(&mut self, seen: &Seen) -> Option<Report> {
        let generation = self.generation?;
        let id = (seen.numbers[0], seen.numbers[1]);
        let number = match self.document {
            Some((known, number)) if known == id => number,
            _ => {
                self.documents += 1;
                self.document = Some((id, self.documents));
                self.documents
            }
        };
        let document = Document {
            generation,
            top: number,
            frame: number,
            frame_id: 0,
            top_origin: seen.origin.clone(),
            origin: seen.origin.clone(),
        };
        let report = (document, seen.numbers[2], vec![seen.form()?]);
        let event = Event::Forms {
            document: report.0.clone(),
            revision: report.1,
            forms: report.2.clone(),
            overflow: false,
        };
        event.valid().then_some(report)
    }

    /// The report to send if the shell doesn't have it yet.
    fn report(&mut self, seen: Option<&Seen>) -> Option<Event> {
        let report = match seen.and_then(|seen| self.describe(seen)) {
            Some(report) => report,
            // Take back the last form. Without one there is nothing to take back.
            None => {
                let (document, revision, forms) = self.reported.as_ref()?;
                if forms.is_empty() {
                    return None;
                }
                (document.clone(), *revision, Vec::new())
            }
        };
        if self.reported.as_ref() == Some(&report) {
            return None;
        }
        if self
            .prepared
            .as_ref()
            .is_some_and(|p| !current(&report, &p.target))
        {
            self.prepared = None;
        }
        self.reported = Some(report.clone());
        Some(Event::Forms {
            document: report.0,
            revision: report.1,
            forms: report.2,
            overflow: false,
        })
    }

    /// Ask the browser what has focus now, four times a second at most.
    pub fn poll(&mut self, runtime: &mut impl Runtime, usable: bool) -> Result<Option<Event>> {
        let now = Instant::now();
        if self.generation.is_none() || !runtime.native() || now < self.next {
            return Ok(None);
        }
        self.next = now + POLL;
        let seen = if usable { runtime.sign_in()? } else { None };
        Ok(self.report(seen.as_ref()))
    }

    /// Answer one private command. `usable` is false for a view that is
    /// hidden, linked, loading, failed or not answering.
    pub fn command(
        &mut self,
        runtime: &mut impl Runtime,
        command: Command,
        usable: bool,
    ) -> Result<Vec<Event>> {
        let refused = |ticket, reason| vec![Event::Refused { ticket, reason }];
        let native = runtime.native();
        Ok(match command {
            Command::Watch {
                forms,
                submits,
                generation,
            } => {
                *self = Self {
                    generation: (forms && native).then_some(generation),
                    documents: self.documents,
                    last_ticket: self.last_ticket,
                    ..Self::default()
                };
                if !forms && !submits {
                    return Ok(Vec::new());
                }
                vec![Event::Capabilities(Capabilities {
                    fill: native,
                    ..Capabilities::default()
                })]
            }
            Command::Prepare { ticket, target } => {
                if !native || self.generation.is_none() {
                    return Ok(refused(ticket, Reason::Unsupported));
                }
                if ticket <= self.last_ticket || !usable || !target.document.top_level() {
                    return Ok(refused(ticket, Reason::Stale));
                }
                self.last_ticket = ticket;
                self.prepared = None;
                let seen = runtime.sign_in()?;
                let mut events: Vec<_> = self.report(seen.as_ref()).into_iter().collect();
                let matches = self
                    .reported
                    .as_ref()
                    .is_some_and(|report| current(report, &target));
                match seen {
                    Some(seen) if matches => {
                        events.push(Event::Prepared {
                            ticket,
                            target: target.clone(),
                        });
                        self.prepared = Some(Prepared {
                            ticket,
                            target,
                            seen,
                            at: Instant::now(),
                        });
                    }
                    _ => events.extend(refused(ticket, Reason::Stale)),
                }
                events
            }
            Command::Fill {
                ticket,
                target,
                values,
            } => {
                if !native {
                    return Ok(refused(ticket, Reason::Unsupported));
                }
                // One try for each ticket, whatever comes of it.
                let Some(prepared) = self.prepared.take() else {
                    return Ok(refused(ticket, Reason::Stale));
                };
                if prepared.ticket != ticket
                    || prepared.target != target
                    || prepared.at.elapsed() >= TICKET
                    || !usable
                {
                    return Ok(refused(ticket, Reason::Stale));
                }
                // The shell may fill some of the fields. The browser still
                // checks the whole form, and leaves the others alone.
                let mut chosen = Vec::new();
                for (id, role) in prepared.seen.fields() {
                    let wanted = target
                        .fields
                        .iter()
                        .any(|field| field.id == id && Some(field.role) == role);
                    let value = values
                        .iter()
                        .find(|(r, _)| wanted && Some(*r) == role)
                        .map_or(&[][..], |(_, secret)| secret.expose());
                    chosen.push(value);
                }
                let wanted = chosen.iter().filter(|value| !value.is_empty()).count();
                if wanted != target.fields.len() {
                    return Ok(refused(ticket, Reason::Unsafe));
                }
                self.next = Instant::now();
                match runtime.fill(&prepared.seen, &chosen)? {
                    Ok(()) => vec![Event::Filled {
                        ticket,
                        roles: target.roles(),
                    }],
                    Err(reason) => refused(ticket, reason),
                }
            }
            Command::Capture { ticket, .. }
            | Command::InspectUsername { ticket }
            | Command::Take { ticket } => refused(ticket, Reason::Unsupported),
            Command::Drop { ticket } => {
                if self.prepared.as_ref().is_some_and(|p| p.ticket == ticket) {
                    self.prepared = None;
                }
                Vec::new()
            }
        })
    }
}

fn current(report: &Report, target: &Target) -> bool {
    report.0 == target.document
        && report.1 == target.revision
        && report.2.iter().any(|form| target.matches(form))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::forms::Secret;
    use serde_json::json;

    const ORIGIN: &str = "https://site.test";

    #[derive(Default)]
    struct Fake {
        native: bool,
        seen: Option<Seen>,
        answer: Option<Result<(), Reason>>,
        reads: usize,
        /// The length of every value of every write.
        writes: Vec<Vec<usize>>,
    }

    impl Runtime for Fake {
        fn native(&self) -> bool {
            self.native
        }
        fn sign_in(&mut self) -> Result<Option<Seen>> {
            assert!(self.native, "a stock runtime was asked for a form");
            self.reads += 1;
            Ok(self.seen.clone())
        }
        fn fill(&mut self, seen: &Seen, values: &[&[u8]]) -> Result<Result<(), Reason>> {
            assert!(self.native, "a stock runtime was asked to write");
            assert_eq!(Some(seen), self.seen.as_ref());
            self.writes.push(values.iter().map(|v| v.len()).collect());
            Ok(self.answer.unwrap_or(Ok(())))
        }
    }

    fn seen(document: u64, focused: u64) -> Seen {
        let numbers = [2, document, 77, 10, 0, focused, 11, 0, 12, 1];
        Seen::parse(&json!({"mellow":1,"origin":ORIGIN,"target":numbers})).unwrap()
    }

    fn watch(sign_in: &mut SignIn, fake: &mut Fake) -> Vec<Event> {
        let command = Command::Watch {
            forms: true,
            submits: false,
            generation: 5,
        };
        sign_in.command(fake, command, true).unwrap()
    }

    fn target(event: &Event, fields: &[usize]) -> Target {
        let Event::Forms {
            document,
            revision,
            forms,
            ..
        } = event
        else {
            panic!("no report")
        };
        Target {
            document: document.clone(),
            revision: *revision,
            id: forms[0].id,
            purpose: forms[0].purpose,
            fields: fields.iter().map(|i| forms[0].fields[*i].clone()).collect(),
        }
    }

    fn values(target: &Target) -> Vec<(Role, Secret)> {
        target
            .roles()
            .into_iter()
            .map(|role| (role, Secret::new(b"synthetic".to_vec()).unwrap()))
            .collect()
    }

    fn ready() -> (SignIn, Fake, Event) {
        let mut fake = Fake {
            native: true,
            seen: Some(seen(3, 12)),
            ..Fake::default()
        };
        let mut sign_in = SignIn::default();
        watch(&mut sign_in, &mut fake);
        let report = sign_in.poll(&mut fake, true).unwrap().unwrap();
        (sign_in, fake, report)
    }

    fn refused(events: &[Event], reason: Reason) -> bool {
        matches!(events, [.., Event::Refused { reason: r, .. }] if *r == reason)
    }

    #[test]
    fn a_stock_runtime_reports_nothing_and_refuses_everything() {
        let mut fake = Fake::default();
        let mut sign_in = SignIn::default();
        let caps = watch(&mut sign_in, &mut fake);
        assert!(matches!(caps[..], [Event::Capabilities(c)] if c == Capabilities::default()));
        assert!(sign_in.poll(&mut fake, true).unwrap().is_none());
        // A target that a patched runtime would accept.
        let (_, _, report) = ready();
        let target = target(&report, &[0, 1]);
        let commands = [
            Command::Prepare {
                ticket: 1,
                target: target.clone(),
            },
            Command::Fill {
                ticket: 1,
                values: values(&target),
                target: target.clone(),
            },
            Command::Capture { ticket: 2, target },
            Command::InspectUsername { ticket: 3 },
            Command::Take { ticket: 4 },
        ];
        for command in commands {
            let events = sign_in.command(&mut fake, command, true).unwrap();
            assert!(refused(&events, Reason::Unsupported));
        }
        assert_eq!((fake.reads, fake.writes.len()), (0, 0));
    }

    #[test]
    fn a_prepared_form_is_written_once() {
        let (mut sign_in, mut fake, report) = ready();
        assert!(report.valid());
        let target = target(&report, &[0, 1]);
        let prepare = Command::Prepare {
            ticket: 1,
            target: target.clone(),
        };
        let events = sign_in.command(&mut fake, prepare, true).unwrap();
        assert!(matches!(&events[..], [Event::Prepared { ticket: 1, target: t }] if *t == target));
        let fill = || Command::Fill {
            ticket: 1,
            target: target.clone(),
            values: values(&target),
        };
        let events = sign_in.command(&mut fake, fill(), true).unwrap();
        assert!(
            matches!(&events[..], [Event::Filled { ticket: 1, roles }] if *roles == target.roles())
        );
        assert_eq!(fake.writes, [[9, 9]]);
        // The same ticket again, and an older one for a new request.
        assert!(refused(
            &sign_in.command(&mut fake, fill(), true).unwrap(),
            Reason::Stale
        ));
        let again = Command::Prepare { ticket: 1, target };
        assert!(refused(
            &sign_in.command(&mut fake, again, true).unwrap(),
            Reason::Stale
        ));
        assert_eq!(fake.writes.len(), 1);
    }

    #[test]
    fn one_chosen_field_leaves_the_other_alone() {
        let (mut sign_in, mut fake, report) = ready();
        let target = target(&report, &[1]);
        let prepare = Command::Prepare {
            ticket: 1,
            target: target.clone(),
        };
        sign_in.command(&mut fake, prepare, true).unwrap();
        let fill = Command::Fill {
            ticket: 1,
            values: values(&target),
            target,
        };
        let events = sign_in.command(&mut fake, fill, true).unwrap();
        assert!(matches!(events[..], [Event::Filled { .. }]));
        assert_eq!(fake.writes, [[0, 9]]);
    }

    #[test]
    fn nothing_is_written_after_the_page_or_the_view_changed() {
        type Change = fn(&mut SignIn, &mut Fake) -> bool;
        let changes: [(Change, Reason); 7] = [
            // Another document at the same address, such as a reload.
            (
                |_, fake| fake.seen.replace(seen(4, 12)).is_some(),
                Reason::Stale,
            ),
            (|_, fake| fake.seen.take().is_some(), Reason::Stale),
            (
                |sign_in, _| {
                    sign_in.interrupt();
                    true
                },
                Reason::Stale,
            ),
            (
                |sign_in, fake| !watch(sign_in, fake).is_empty(),
                Reason::Stale,
            ),
            (
                |sign_in, fake| {
                    let drop = Command::Drop { ticket: 1 };
                    sign_in.command(fake, drop, true).unwrap().is_empty()
                },
                Reason::Stale,
            ),
            // Hidden, loading or not answering when the value arrives.
            (|_, _| false, Reason::Stale),
            // The browser itself finds the form changed.
            (
                |_, fake| fake.answer.replace(Err(Reason::Partial)).is_none(),
                Reason::Partial,
            ),
        ];
        for (index, (change, reason)) in changes.into_iter().enumerate() {
            let (mut sign_in, mut fake, report) = ready();
            let target = target(&report, &[0, 1]);
            let prepare = Command::Prepare {
                ticket: 1,
                target: target.clone(),
            };
            sign_in.command(&mut fake, prepare, true).unwrap();
            let usable = change(&mut sign_in, &mut fake);
            // A poll between approval and delivery sees the change first.
            if index < 2 {
                sign_in.next = Instant::now();
                assert!(sign_in.poll(&mut fake, true).unwrap().is_some());
            }
            let fill = Command::Fill {
                ticket: 1,
                values: values(&target),
                target,
            };
            let events = sign_in.command(&mut fake, fill, usable).unwrap();
            assert!(refused(&events, reason), "change {index}");
            assert_eq!(fake.writes.len(), usize::from(index == 6), "change {index}");
        }
    }

    #[test]
    fn a_ticket_expires_and_a_foreign_target_never_prepares() {
        let (mut sign_in, mut fake, report) = ready();
        let target = target(&report, &[0, 1]);
        let mut foreign = target.clone();
        foreign.document.frame_id = 7;
        foreign.document.frame += 1;
        foreign.document.origin = "https://other.test".into();
        let mut renumbered = target.clone();
        renumbered.fields[0].id = 99;
        let mut retyped = target.clone();
        retyped.fields[1].role = Role::NewPassword;
        let mut revised = target.clone();
        revised.revision += 1;
        for (ticket, other) in [foreign, renumbered, retyped, revised]
            .into_iter()
            .enumerate()
        {
            let prepare = Command::Prepare {
                ticket: 1 + ticket as u64,
                target: other,
            };
            let events = sign_in.command(&mut fake, prepare, true).unwrap();
            assert!(refused(&events, Reason::Stale));
        }
        let prepare = Command::Prepare {
            ticket: 9,
            target: target.clone(),
        };
        sign_in.command(&mut fake, prepare, true).unwrap();
        sign_in.prepared.as_mut().unwrap().at = Instant::now() - TICKET;
        let fill = Command::Fill {
            ticket: 9,
            values: values(&target),
            target,
        };
        let events = sign_in.command(&mut fake, fill, true).unwrap();
        assert!(refused(&events, Reason::Stale));
        assert!(fake.writes.is_empty());
    }

    #[test]
    fn a_form_that_lost_focus_is_taken_back_once() {
        let (mut sign_in, mut fake, first) = ready();
        sign_in.next = Instant::now();
        assert!(sign_in.poll(&mut fake, true).unwrap().is_none());
        fake.seen = None;
        sign_in.next = Instant::now();
        let gone = sign_in.poll(&mut fake, true).unwrap().unwrap();
        assert!(gone.valid());
        assert!(matches!(&gone, Event::Forms { forms, .. } if forms.is_empty()));
        sign_in.next = Instant::now();
        assert!(sign_in.poll(&mut fake, true).unwrap().is_none());
        // A hidden view is not even asked.
        let reads = fake.reads;
        fake.seen = Some(seen(3, 12));
        sign_in.next = Instant::now();
        assert!(sign_in.poll(&mut fake, false).unwrap().is_none());
        assert_eq!(fake.reads, reads);
        // The same document keeps its number, and a new one gets the next.
        sign_in.next = Instant::now();
        let back = sign_in.poll(&mut fake, true).unwrap().unwrap();
        assert_eq!(target(&back, &[0]).document, target(&first, &[0]).document);
        fake.seen = Some(seen(4, 12));
        sign_in.next = Instant::now();
        let next = sign_in.poll(&mut fake, true).unwrap().unwrap();
        assert_eq!(target(&next, &[0]).document.top, 2);
    }

    #[test]
    fn only_a_complete_report_of_this_version_counts() {
        let good = json!({"mellow":1,"origin":ORIGIN,"target":[2,3,77,10,0,12,11,0,12,1]});
        assert!(Seen::parse(&good).is_some());
        let mut edits: Vec<Value> = Vec::new();
        for (key, value) in [
            ("mellow", json!(2)),
            ("mellow", Value::Null),
            ("origin", Value::Null),
            ("target", json!([])),
            ("target", json!([2, 3, 77, 10, 0, 12, 11, 0, 12])),
            ("target", json!([2, 3, 0, 10, 0, 12, 11, 0, 12, 1])),
            ("target", json!([2, 3, 77, 0, 0, 12, 11, 0, 12, 1])),
            ("target", json!([2, 3, 77, 10, 6, 12, 11, 0, 12, 1])),
            ("target", json!([2, 3, 77, 10, 0, 13, 11, 0, 12, 1])),
            ("target", json!([2, 3, 77, 10, 0, 12, 11, 5, 12, 1])),
            ("target", json!([2, 3, 77, 10, 0, 12, 0, 0, 12, 1])),
            ("target", json!([2, 3, 77, 10, 0, 12, 11, 0, 12, -1])),
            ("target", json!([2, 3, 77, 10, 0, 12, 11, 0, "12", 1])),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            edits.push(bad);
        }
        for bad in edits {
            assert!(Seen::parse(&bad).is_none(), "{bad}");
        }
        // An origin that is no https origin gives no report to the shell.
        let mut sign_in = SignIn::default();
        let mut fake = Fake {
            native: true,
            ..Fake::default()
        };
        watch(&mut sign_in, &mut fake);
        for origin in ["http://site.test", "https://site.test/", "null", ""] {
            let mut other = good.clone();
            other["origin"] = json!(origin);
            fake.seen = Seen::parse(&other);
            sign_in.next = Instant::now();
            assert!(sign_in.poll(&mut fake, true).unwrap().is_none(), "{origin}");
        }
    }

    #[test]
    fn the_request_is_what_the_runtime_reads() {
        let request = seen(3, 12).request("w1", &[b"", b"ab"]).unwrap();
        let mut expected = Vec::new();
        expected.extend_from_slice(&2u32.to_le_bytes());
        expected.extend_from_slice(b"w1");
        expected.extend_from_slice(&(ORIGIN.len() as u32).to_le_bytes());
        expected.extend_from_slice(ORIGIN.as_bytes());
        expected.extend_from_slice(&10u32.to_le_bytes());
        for number in [2u64, 3, 77, 10, 0, 12, 11, 0, 12, 1] {
            expected.extend_from_slice(&number.to_le_bytes());
        }
        expected.extend_from_slice(&2u32.to_le_bytes());
        expected.extend_from_slice(&0u32.to_le_bytes());
        expected.extend_from_slice(&2u32.to_le_bytes());
        expected.extend_from_slice(b"ab");
        assert_eq!(*request, expected);
        assert!(seen(3, 12).request("w1", &[b"ab"]).is_err());
    }

    #[test]
    fn an_unclear_answer_counts_as_a_partial_write() {
        let answer = |outcome: Value, written: Value| json!({"mellow":1,"outcome":outcome,"written":written});
        assert_eq!(outcome(&answer(json!(0), json!(2)), 2), Ok(()));
        assert_eq!(outcome(&answer(json!(1), json!(0)), 2), Err(Reason::Stale));
        assert_eq!(outcome(&answer(json!(2), json!(0)), 2), Err(Reason::Unsafe));
        assert_eq!(
            outcome(&answer(json!(3), json!(0)), 2),
            Err(Reason::Unsupported)
        );
        for (result, written) in [(0, 1), (1, 1), (2, 1), (3, 2), (4, 0), (4, 1), (9, 0)] {
            let data = answer(json!(result), json!(written));
            assert_eq!(outcome(&data, 2), Err(Reason::Partial), "{data}");
        }
        assert_eq!(
            outcome(&json!({"outcome":0,"written":2}), 2),
            Err(Reason::Partial)
        );
        assert_eq!(outcome(&json!(null), 2), Err(Reason::Partial));
    }
}
