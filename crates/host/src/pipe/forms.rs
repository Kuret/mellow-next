//! One route per view. A command in this queue has no conversion to input,
//! linked steps, replayable controls or ordinary browser events.
use super::{Control, Pending, PipeHost, State, WebAction, WebEvent};
use mellow_surface::forms::{Command, Document, Event, Form, Target};
use std::sync::{atomic::Ordering, mpsc};
use std::time::{Duration, Instant};

pub(super) enum Message {
    Ordinary(Control),
    Private(Command),
}

#[derive(Default)]
pub(super) struct Route {
    generation: Option<u64>,
    latest: Option<(Document, u64, Vec<Form>)>,
    last_ticket: u64,
    request: Option<Request>,
    events: Vec<Event>,
}

struct Request {
    ticket: u64,
    target: Target,
    start: Instant,
    phase: Phase,
}

#[derive(PartialEq)]
enum Phase {
    Preparing,
    Ready,
    Sent,
}

impl Route {
    pub(super) fn invalidate(&mut self) {
        self.latest = None;
        self.request = None;
        self.events.clear();
    }

    fn current(&self, target: &Target) -> bool {
        self.latest
            .as_ref()
            .is_some_and(|(document, revision, forms)| {
                document == &target.document
                    && *revision == target.revision
                    && forms.iter().any(|form| target.matches(form))
            })
    }

    fn authorize(&mut self, command: &Command, now: Instant) -> bool {
        if !command.valid() {
            return false;
        }
        match command {
            Command::Watch {
                generation,
                forms,
                submits,
            } => {
                self.invalidate();
                self.generation = (*forms || *submits).then_some(*generation);
            }
            Command::Prepare { ticket, target } => {
                if *ticket <= self.last_ticket
                    || !self.current(target)
                    || !target.document.top_level()
                {
                    return false;
                }
                self.last_ticket = *ticket;
                self.request = Some(Request {
                    ticket: *ticket,
                    target: target.clone(),
                    start: now,
                    phase: Phase::Preparing,
                });
            }
            Command::Fill { ticket, target, .. } => {
                if !self.current(target) {
                    return false;
                }
                let Some(request) = &mut self.request else {
                    return false;
                };
                if request.ticket != *ticket
                    || request.phase != Phase::Ready
                    || request.target != *target
                    || now.duration_since(request.start) >= Duration::from_secs(60)
                {
                    return false;
                }
                request.phase = Phase::Sent;
            }
            Command::Drop { ticket } => {
                if self.request.as_ref().is_some_and(|r| r.ticket == *ticket) {
                    self.request = None;
                }
            }
            // No private readback until an adapter proves the capture path.
            Command::Capture { .. } | Command::Take { .. } | Command::InspectUsername { .. } => {
                return false;
            }
        }
        true
    }

    fn receive(&mut self, event: Event) {
        let Some(generation) = self.generation else {
            return;
        };
        if !event.valid() {
            return;
        }
        match &event {
            Event::Capabilities(_) => self.events.retain(|e| !matches!(e, Event::Capabilities(_))),
            Event::Forms {
                document,
                revision,
                forms,
                overflow,
            } if document.generation == generation && document.top_level() => {
                self.latest = (!overflow).then(|| (document.clone(), *revision, forms.clone()));
                self.events.retain(|e| !matches!(e, Event::Forms { .. }));
                if self
                    .request
                    .as_ref()
                    .is_some_and(|r| r.phase != Phase::Sent && !self.current(&r.target))
                {
                    self.request = None;
                    self.events.retain(|e| !matches!(e, Event::Prepared { .. }));
                }
            }
            Event::Prepared { ticket, target } if self.current(target) => {
                let Some(request) = &mut self.request else {
                    return;
                };
                if request.ticket != *ticket
                    || request.phase != Phase::Preparing
                    || request.target != *target
                    || request.start.elapsed() >= Duration::from_secs(60)
                {
                    return;
                }
                request.phase = Phase::Ready;
            }
            Event::Filled { ticket, roles }
                if self.request.as_ref().is_some_and(|r| {
                    r.ticket == *ticket && r.phase == Phase::Sent && r.target.roles() == *roles
                }) =>
            {
                self.request = None
            }
            Event::Refused { ticket, .. }
                if self.request.as_ref().is_some_and(|r| r.ticket == *ticket) =>
            {
                self.request = None
            }
            _ => return,
        }
        if self.events.len() < 32 {
            self.events.push(event);
        }
    }
}

impl State {
    pub(super) fn form_event(&self, event: Event) {
        let mut route = self.forms.lock().unwrap();
        if !self.stop.load(Ordering::Acquire) && !self.frozen.load(Ordering::Acquire) {
            route.receive(event);
            drop(route);
            self.notify_window();
        }
    }

    pub(super) fn form_navigation(&self, event: &WebEvent) {
        if matches!(
            event,
            WebEvent::Loading { running: true, .. }
                | WebEvent::Address {
                    same_document: false,
                    ..
                }
                | WebEvent::Failure { .. }
        ) {
            self.forms.lock().unwrap().invalidate();
        }
    }
}

impl Pending {
    pub(super) fn take_form(&self) -> Option<Command> {
        let mut queue = self.fifo.lock().unwrap();
        if !matches!(queue.front(), Some(Message::Private(_))) {
            return None;
        }
        let Some(Message::Private(command)) = queue.pop_front() else {
            unreachable!()
        };
        Some(command)
    }

    fn cancel(&self) {
        self.fifo
            .lock()
            .unwrap()
            .retain(|m| !matches!(m, Message::Private(_)));
    }
}

impl PipeHost {
    pub(super) fn post_form(&self, command: Command) -> bool {
        if !self.web
            || self.once
            || !matches!(
                self.engine,
                Some(crate::Engine::Chromium | crate::Engine::Gecko | crate::Engine::WebKit)
            )
            || self.fixed
            || self.state.stop.load(Ordering::Acquire)
            || self.state.frozen.load(Ordering::Acquire)
        {
            return false;
        }
        let mut route = self.state.forms.lock().unwrap();
        let mut queue = self.control.fifo.lock().unwrap();
        if self.state.stop.load(Ordering::Acquire)
            || queue.len() >= 256
            || !route.authorize(&command, Instant::now())
        {
            return false;
        }
        if matches!(command, Command::Watch { .. }) {
            queue.retain(|m| !matches!(m, Message::Private(_)));
        }
        if let Command::Drop { ticket } = command {
            queue.retain(|m|!matches!(m,Message::Private(Command::Fill{ticket:t,..}|Command::Prepare{ticket:t,..}) if *t==ticket));
        }
        queue.push_back(Message::Private(command));
        drop(queue);
        drop(route);
        if matches!(
            self.wake.try_send(()),
            Err(mpsc::TrySendError::Disconnected(_))
        ) {
            self.control.cancel();
            return false;
        }
        true
    }

    pub(super) fn interrupt_forms(&self, message: &Control) {
        if matches!(
            message,
            Control::Freeze(true)
                | Control::Inspector(..)
                | Control::Web(
                    WebAction::Focus(false)
                        | WebAction::Back
                        | WebAction::Forward
                        | WebAction::Reload { .. }
                        | WebAction::Load(_)
                )
        ) {
            let mut route = self.state.forms.lock().unwrap();
            route.invalidate();
            self.control.cancel();
        }
    }

    pub(super) fn drain_forms(&self) -> Vec<Event> {
        std::mem::take(&mut self.state.forms.lock().unwrap().events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::forms::{Field, Purpose, Role, Secret};

    fn reported(route: &mut Route) -> Target {
        let document = Document {
            generation: 1,
            top: 4,
            frame: 4,
            frame_id: 0,
            top_origin: "https://site.test".into(),
            origin: "https://site.test".into(),
        };
        let fields = vec![Field {
            id: 1,
            role: Role::Username,
            min: None,
            max: None,
            patterned: false,
        }];
        let target = Target {
            document: document.clone(),
            revision: 2,
            id: 3,
            purpose: Purpose::Username,
            fields: fields.clone(),
        };
        assert!(route.authorize(
            &Command::Watch {
                forms: true,
                submits: false,
                generation: 1
            },
            Instant::now()
        ));
        route.receive(Event::Forms {
            document,
            revision: 2,
            forms: vec![Form {
                id: 3,
                purpose: Purpose::Username,
                fields,
                focused: Some(1),
            }],
            overflow: false,
        });
        target
    }

    fn fill(target: &Target) -> Command {
        Command::Fill {
            ticket: 5,
            target: target.clone(),
            values: vec![(Role::Username, Secret::new(b"fixture".to_vec()).unwrap())],
        }
    }

    #[test]
    fn one_acknowledgement_allows_one_dispatch_in_one_view() {
        let mut route = Route::default();
        let target = reported(&mut route);
        let mut other = Route::default();
        reported(&mut other);
        let now = Instant::now();
        let prepare = Command::Prepare {
            ticket: 5,
            target: target.clone(),
        };
        assert!(route.authorize(&prepare, now));
        route.receive(Event::Prepared {
            ticket: 4,
            target: target.clone(),
        });
        assert!(!route.authorize(&fill(&target), now));
        for pane in [&mut route, &mut other] {
            pane.receive(Event::Prepared {
                ticket: 5,
                target: target.clone(),
            });
        }
        assert!(!other.authorize(&fill(&target), now));
        assert!(route.authorize(&fill(&target), now));
        assert!(!route.authorize(&fill(&target), now));
        assert!(!route.authorize(&prepare, now));
    }

    #[test]
    fn expiry_and_document_replacement_revoke_a_choice() {
        let mut route = Route::default();
        let target = reported(&mut route);
        let now = Instant::now();
        assert!(route.authorize(
            &Command::Prepare {
                ticket: 5,
                target: target.clone()
            },
            now
        ));
        route.receive(Event::Prepared {
            ticket: 5,
            target: target.clone(),
        });
        assert!(!route.authorize(&fill(&target), now + Duration::from_secs(60)));
        route.invalidate();
        assert!(!route.authorize(&fill(&target), now));
        route.receive(Event::Values {
            ticket: 5,
            values: vec![(Role::Username, Secret::new(b"fixture".to_vec()).unwrap())],
        });
        assert!(route.events.is_empty());
    }
}
