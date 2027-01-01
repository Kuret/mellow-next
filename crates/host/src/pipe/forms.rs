//! One route per view. A command in this queue has no conversion to input,
//! linked steps, replayable controls or ordinary browser events.
use super::{Control, Pending, PipeHost, State, WebAction, WebEvent};
use mellow_surface::forms::{Command, Document, Event, Form, Target};
use std::sync::{atomic::Ordering, mpsc};
use std::time::{Duration, Instant};

fn cancels(command: &Command) -> bool {
    matches!(
        command,
        Command::Watch {
            forms: false,
            submits: false,
            ..
        } | Command::Drop { .. }
    )
}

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

    fn still_requested(&self, command: &Command) -> bool {
        match command {
            Command::Fill { ticket, target, .. } | Command::Prepare { ticket, target } => {
                self.current(target)
                    && self.request.as_ref().is_some_and(|request| {
                        request.ticket == *ticket
                            && request.target == *target
                            && request.start.elapsed() < Duration::from_secs(60)
                            && matches!(
                                (&request.phase, command),
                                (Phase::Sent, Command::Fill { .. })
                                    | (Phase::Preparing, Command::Prepare { .. })
                            )
                    })
            }
            Command::Watch {
                generation,
                forms,
                submits,
            } => self.generation == (*forms || *submits).then_some(*generation),
            Command::Drop { .. } => true,
            _ => false,
        }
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
            Event::Capabilities(c) => {
                if !c.fill {
                    self.invalidate();
                }
                self.events.retain(|e| !matches!(e, Event::Capabilities(_)));
            }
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
        } else {
            self.invalidate();
            self.generation = None;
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
    pub(super) fn has_form(&self) -> bool {
        matches!(self.fifo.lock().unwrap().front(), Some(Message::Private(_)))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn needs_settle(&self) -> bool {
        matches!(
            self.fifo.lock().unwrap().front(),
            Some(Message::Private(
                Command::Prepare { .. } | Command::Fill { .. }
            ))
        )
    }

    pub(super) fn take_form(&self, state: &State) -> Option<Command> {
        if !self.has_form() {
            return None;
        }
        let route = state.forms.lock().unwrap();
        let mut queue = self.fifo.lock().unwrap();
        while matches!(queue.front(), Some(Message::Private(_))) {
            let Some(Message::Private(command)) = queue.pop_front() else {
                unreachable!()
            };
            if !state.stop.load(Ordering::Acquire)
                && (cancels(&command) || !state.frozen.load(Ordering::Acquire))
                && route.still_requested(&command)
            {
                return Some(command);
            }
        }
        None
    }

    pub(super) fn cancel(&self) {
        self.fifo
            .lock()
            .unwrap()
            .retain(|m| !matches!(m, Message::Private(command) if !cancels(command)));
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
            || (self.state.frozen.load(Ordering::Acquire) && !cancels(&command))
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
            queue.retain(|m| {
                !matches!(m, Message::Private(
                    Command::Fill{ticket:t,..} | Command::Prepare{ticket:t,..}
                ) if *t==ticket)
            });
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
            route.generation = None;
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

    fn test_host(engine: crate::Engine) -> (PipeHost, mpsc::Receiver<()>) {
        let (wake, reader) = mpsc::sync_channel(1);
        (
            PipeHost {
                engine: Some(engine),
                once: false,
                state: Default::default(),
                control: Default::default(),
                wake,
                worker: None,
                view: None,
                profile: None,
                owner: None,
                size: crate::Size::new(700, 460),
                web: true,
                fixed: false,
                seated: false,
                linked: false,
                inspectable: false,
                capture: false,
            },
            reader,
        )
    }

    #[test]
    fn ladybird_never_receives_private_commands() {
        use crate::Host;
        let (host, reader) = test_host(crate::Engine::Ladybird);
        let target = reported(&mut Route::default());
        for command in [
            Command::Watch {
                forms: true,
                submits: true,
                generation: 1,
            },
            Command::Prepare {
                ticket: 5,
                target: target.clone(),
            },
            fill(&target),
            Command::Capture { ticket: 5, target },
            Command::InspectUsername { ticket: 5 },
            Command::Take { ticket: 5 },
            Command::Drop { ticket: 5 },
        ] {
            assert!(!host.forms(command));
        }
        assert!(host.form_events().is_empty() && reader.try_recv().is_err());
        assert!(!host.control.has_form());
    }

    #[test]
    fn cancellation_reaches_a_frozen_view_without_waiting_for_native_input() {
        use crate::Host;
        let (host, _reader) = test_host(crate::Engine::WebKit);
        host.freeze(true);
        assert!(host.forms(Command::Watch {
            forms: false,
            submits: false,
            generation: 1
        }));
        assert!(!host.forms(Command::Watch {
            forms: true,
            submits: false,
            generation: 2
        }));
        assert!(matches!(host.control.pop(), Some(Control::Freeze(true))));
        #[cfg(target_os = "linux")]
        assert!(!host.control.needs_settle());
        assert!(matches!(
            host.control.take_form(&host.state),
            Some(Command::Watch { forms: false, .. })
        ));
    }

    #[test]
    fn cancellation_and_navigation_remove_a_fill_waiting_behind_other_input() {
        use crate::Host;
        for cancel in [true, false] {
            let (host, _reader) = test_host(crate::Engine::Chromium);
            let target = reported(&mut host.state.forms.lock().unwrap());
            assert!(host.forms(Command::Prepare {
                ticket: 5,
                target: target.clone()
            }));
            assert!(matches!(
                host.control.take_form(&host.state),
                Some(Command::Prepare { .. })
            ));
            host.state.form_event(Event::Prepared {
                ticket: 5,
                target: target.clone(),
            });
            host.web(WebAction::Zoom(100));
            assert!(host.forms(fill(&target)));
            assert!(!host.control.has_form());
            if cancel {
                assert!(host.forms(Command::Drop { ticket: 5 }));
            } else {
                host.state.enqueue(WebEvent::Loading {
                    running: true,
                    back: false,
                    forward: false,
                });
            }
            assert!(matches!(
                host.control.pop(),
                Some(Control::Web(WebAction::Zoom(100)))
            ));
            assert!(!matches!(
                host.control.take_form(&host.state),
                Some(Command::Fill { .. })
            ));
        }
    }
}
