//! One route per view. A command in this queue has no conversion to input,
//! linked steps, replayable controls or ordinary browser events.
use super::{Control, Pending, PipeHost, State, WebAction, WebEvent};
use mellow_surface::forms::{Capabilities, Command, Document, Event, Form, Target};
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
    watch_forms: bool,
    watch_submits: bool,
    capabilities: Capabilities,
    last_offer: u64,
    save: Option<Save>,
    request: Option<Request>,
    events: Vec<Event>,
}

// A submission is an offer, never permission to read. The shell can
// redeem its ticket only once, on this view's original watch.
struct Save {
    ticket: u64,
    source: Target,
    until: Instant,
    phase: SavePhase,
}

#[derive(PartialEq)]
enum SavePhase {
    CaptureQueued,
    Capturing,
    Offered,
    TakeQueued,
    Taking,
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
        self.save = None;
        self.capabilities = Capabilities::default();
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

    fn dispatch(&mut self, command: &Command) -> bool {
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
            Command::Capture { ticket, target } => {
                if !self.current(target) {
                    return false;
                }
                let Some(save) = &mut self.save else {
                    return false;
                };
                if save.ticket != *ticket
                    || save.source != *target
                    || save.phase != SavePhase::CaptureQueued
                    || Instant::now() >= save.until
                {
                    return false;
                }
                save.phase = SavePhase::Capturing;
                true
            }
            Command::Take { ticket } => {
                let Some(save) = &mut self.save else {
                    return false;
                };
                if save.ticket != *ticket
                    || save.phase != SavePhase::TakeQueued
                    || Instant::now() >= save.until
                {
                    return false;
                }
                save.phase = SavePhase::Taking;
                true
            }
            Command::InspectUsername { .. } => false,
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
                self.watch_forms = *forms;
                self.watch_submits = *submits;
                self.last_offer = 0;
            }
            Command::Prepare { ticket, target } => {
                if !self.watch_forms
                    || self.save.is_some()
                    || *ticket <= self.last_ticket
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
                if self.save.as_ref().is_some_and(|s| s.ticket == *ticket) {
                    self.save = None;
                }
                self.events.retain(|e| match e {
                    Event::Submitted { ticket: t, .. } | Event::Values { ticket: t, .. } => {
                        t != ticket
                    }
                    _ => true,
                });
                if self.request.as_ref().is_some_and(|r| r.ticket == *ticket) {
                    self.request = None;
                }
            }
            Command::Capture { ticket, target } => {
                if !self.watch_forms
                    || !self.capabilities.capture
                    || self.request.is_some()
                    || self.save.is_some()
                    || *ticket <= self.last_ticket
                    || !self.current(target)
                    || !target.save_source()
                {
                    return false;
                }
                self.last_ticket = *ticket;
                self.save = Some(Save {
                    ticket: *ticket,
                    source: target.clone(),
                    phase: SavePhase::CaptureQueued,
                    until: now + Duration::from_secs(60),
                });
            }
            Command::Take { ticket } => {
                let Some(save) = &mut self.save else {
                    return false;
                };
                if *ticket != save.ticket || save.phase != SavePhase::Offered || now >= save.until {
                    return false;
                }
                save.phase = SavePhase::TakeQueued;
                save.until = save.until.min(now + Duration::from_secs(60));
            }
            Command::InspectUsername { .. } => return false,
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
                if self.capabilities != *c {
                    self.invalidate();
                }
                self.capabilities = *c;
                self.events.retain(|e| !matches!(e, Event::Capabilities(_)));
            }
            Event::Forms {
                document,
                revision,
                forms,
                overflow,
            } if document.generation == generation && document.top_level() => {
                self.latest = (!overflow).then(|| (document.clone(), *revision, forms.clone()));
                self.events
                    .retain(|e| !matches!(e, Event::Forms { .. } | Event::Field(_)));
                if self
                    .request
                    .as_ref()
                    .is_some_and(|r| r.phase != Phase::Sent && !self.current(&r.target))
                {
                    self.request = None;
                    self.events.retain(|e| !matches!(e, Event::Prepared { .. }));
                }
            }
            Event::Field(found)
                if self.watch_forms
                    && self.latest.as_ref().is_some_and(|(doc, revision, forms)| {
                        found.document == *doc
                            && found.document.generation == generation
                            && found.revision == *revision
                            && forms.iter().any(|f| f.focused == Some(found.field))
                    }) =>
            {
                self.events.retain(|e| !matches!(e, Event::Field(_)));
            }
            Event::Submitted { ticket, source }
                if source.document.generation == generation && source.save_source() =>
            {
                let now = Instant::now();
                if let Some(save) = &mut self.save
                    && save.phase == SavePhase::Capturing
                {
                    if save.ticket != *ticket || save.source != *source || now >= save.until {
                        return;
                    }
                    save.phase = SavePhase::Offered;
                } else {
                    if !self.watch_submits
                        || !self.capabilities.submits
                        || *ticket <= self.last_offer
                        || self.request.is_some()
                        || self
                            .save
                            .as_ref()
                            .is_some_and(|s| s.phase != SavePhase::Offered)
                    {
                        return;
                    }
                    self.last_offer = *ticket;
                    self.save = Some(Save {
                        ticket: *ticket,
                        source: source.clone(),
                        until: now + Duration::from_secs(120),
                        phase: SavePhase::Offered,
                    });
                }
                self.events
                    .retain(|e| !matches!(e, Event::Submitted { .. }));
            }
            Event::Values { ticket, values } => {
                let Some(save) = &self.save else { return };
                if save.ticket != *ticket || save.phase != SavePhase::Taking {
                    return;
                }
                let save = self.save.take().unwrap();
                if Instant::now() >= save.until
                    || values.len() != 2
                    || !save.source.fields.iter().any(|f| f.role == values[1].0)
                {
                    return;
                }
            }
            Event::Refused { ticket, .. }
                if self.save.as_ref().is_some_and(|s| s.ticket == *ticket) =>
            {
                self.save = None;
                self.events
                    .retain(|e| !matches!(e, Event::Submitted { .. }));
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
        // Only the native Ladybird profile adapter announces its runtime
        // before any watch. A bundled stock runtime never receives a command.
        if self.ladybird_tab {
            if let Event::Capabilities(c) = &event {
                let allowed = *c
                    == Capabilities {
                        fill: true,
                        ..Default::default()
                    };
                self.ladybird_fill.store(allowed, Ordering::Release);
                if !allowed {
                    self.forms.lock().unwrap().invalidate();
                    return;
                }
            }
            if !self.ladybird_fill.load(Ordering::Acquire)
                || matches!(event, Event::Submitted { .. } | Event::Values { .. })
            {
                return;
            }
        }
        let mut route = self.forms.lock().unwrap();
        if !self.stop.load(Ordering::Acquire) && !self.frozen.load(Ordering::Acquire) {
            route.receive(event);
            drop(route);
            self.notify_window();
        }
    }

    pub(super) fn form_navigation(&self, event: &WebEvent) {
        match event {
            WebEvent::Loading { running: true, .. } => {
                // Chromium also starts loading for pushState. An offer is tied
                // to the live document in the adapter. A real commit below
                // always revokes it, even on a reload of the same URL.
                let mut route = self.forms.lock().unwrap();
                if !route.watch_submits {
                    route.invalidate();
                } else if route.watch_forms {
                    // A combined background watch can keep a submission,
                    // but no old form may serve a fill during a navigation.
                    route.latest = None;
                    route.request = None;
                    route.events.retain(|event| {
                        matches!(
                            event,
                            Event::Capabilities(_)
                                | Event::Submitted { .. }
                                | Event::Values { .. }
                                | Event::Refused { .. }
                        )
                    });
                }
            }
            WebEvent::Address {
                same_document: false,
                ..
            }
            | WebEvent::Failure { .. } => {
                self.forms.lock().unwrap().invalidate();
            }
            _ => {}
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
                Command::Prepare { .. }
                    | Command::Fill { .. }
                    | Command::Capture { .. }
                    | Command::Take { .. }
            ))
        )
    }

    pub(super) fn take_form(&self, state: &State) -> Option<Command> {
        if !self.has_form() {
            return None;
        }
        let mut route = state.forms.lock().unwrap();
        let mut queue = self.fifo.lock().unwrap();
        while matches!(queue.front(), Some(Message::Private(_))) {
            let Some(Message::Private(command)) = queue.pop_front() else {
                unreachable!()
            };
            if !state.stop.load(Ordering::Acquire)
                && (cancels(&command) || !state.frozen.load(Ordering::Acquire))
                && route.dispatch(&command)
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
            || !match self.engine {
                Some(crate::Engine::Chromium | crate::Engine::Gecko | crate::Engine::WebKit) => {
                    true
                }
                Some(crate::Engine::Ladybird) => {
                    crate::Host::ladybird_fill(self)
                        && matches!(
                            command,
                            Command::Watch { submits: false, .. }
                                | Command::Prepare { .. }
                                | Command::Fill { .. }
                                | Command::Drop { .. }
                        )
                }
                _ => false,
            }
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
                    Command::Fill{ticket:t,..} | Command::Prepare{ticket:t,..} | Command::Capture{ticket:t,..} | Command::Take{ticket:t}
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

    #[test]
    fn only_a_current_focused_field_can_position_the_button() {
        let mut route = Route::default();
        let target = reported(&mut route);
        route.events.clear();
        let mut found = mellow_surface::forms::FieldBox {
            document: target.document,
            revision: target.revision,
            field: 1,
            x: 4,
            y: 8,
            width: 120,
            height: 24,
            view_width: 800,
            view_height: 600,
        };
        let mut bytes = Vec::new();
        Event::Field(found.clone()).write(&mut bytes).unwrap();
        route.receive(Event::read(&mut bytes.as_slice()).unwrap());
        assert_eq!(route.events.len(), 1);
        found.x = 7;
        route.receive(Event::Field(found.clone()));
        found.field = 2;
        route.receive(Event::Field(found.clone()));
        found.field = 1;
        found.revision += 1;
        route.receive(Event::Field(found.clone()));
        found.revision -= 1;
        found.document.top += 1;
        route.receive(Event::Field(found));
        assert!(
            matches!(route.events.as_slice(), [Event::Field(b)] if b.x == 7 && b.field == 1 && b.revision == target.revision && b.document.top == 4)
        );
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
    fn unannounced_ladybird_never_receives_private_commands() {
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
    fn only_a_regular_ladybird_tab_with_bound_writes_can_fill() {
        use crate::Host;
        let (mut host, _reader) = test_host(crate::Engine::Ladybird);
        let caps = || {
            Event::Capabilities(Capabilities {
                fill: true,
                ..Default::default()
            })
        };
        let watch = || Command::Watch {
            forms: true,
            submits: false,
            generation: 1,
        };
        host.state.form_event(caps());
        assert!(!host.forms(watch()));
        std::sync::Arc::get_mut(&mut host.state)
            .unwrap()
            .ladybird_tab = true;
        assert!(!host.forms(watch()));
        host.state.form_event(caps());
        assert!(host.ladybird_fill());
        assert!(!host.forms(Command::Watch {
            forms: true,
            submits: true,
            generation: 1
        }));
        assert!(host.forms(watch()));
        assert!(matches!(
            host.control.take_form(&host.state),
            Some(Command::Watch { .. })
        ));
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
        assert!(host.forms(fill(&target)));
        assert!(matches!(
            host.control.take_form(&host.state),
            Some(Command::Fill { .. })
        ));
        host.linked = true;
        assert!(!host.forms(watch()));
        host.linked = false;
        host.state
            .form_event(Event::Capabilities(Capabilities::default()));
        assert!(!host.forms(watch()));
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

    fn login_target() -> Target {
        let mut target = reported(&mut Route::default());
        target.purpose = Purpose::SignIn;
        target.fields.push(Field {
            id: 2,
            role: Role::CurrentPassword,
            min: None,
            max: None,
            patterned: false,
        });
        target
    }

    fn observe(route: &mut Route, submits: bool) {
        assert!(route.authorize(
            &Command::Watch {
                generation: 1,
                forms: !submits,
                submits
            },
            Instant::now()
        ));
        route.receive(Event::Capabilities(Capabilities {
            fill: true,
            submits: true,
            capture: true,
            frames: false,
        }));
        route.events.clear();
    }

    fn values(ticket: u64, role: Role) -> Event {
        Event::Values {
            ticket,
            values: vec![
                (Role::Username, Secret::new(b"fixture".to_vec()).unwrap()),
                (role, Secret::new(b"fixture".to_vec()).unwrap()),
            ],
        }
    }

    #[test]
    fn only_a_same_document_history_change_keeps_a_submission_offer() {
        for same_document in [true, false] {
            let (host, _reader) = test_host(crate::Engine::Chromium);
            observe(&mut host.state.forms.lock().unwrap(), true);
            host.state.form_event(Event::Submitted {
                ticket: 11,
                source: login_target(),
            });
            host.state.enqueue(WebEvent::Loading {
                running: true,
                back: false,
                forward: false,
            });
            host.state.enqueue(WebEvent::Address {
                url: login_target().document.origin,
                share: true,
                same_document,
            });
            assert_eq!(
                host.state
                    .forms
                    .lock()
                    .unwrap()
                    .authorize(&Command::Take { ticket: 11 }, Instant::now()),
                same_document
            );
        }
    }

    #[test]
    fn a_save_requires_an_offer_then_one_explicit_take_on_its_own_route() {
        let mut route = Route::default();
        let mut other = Route::default();
        let now = Instant::now();
        let take = Command::Take { ticket: 11 };
        for r in [&mut route, &mut other] {
            observe(r, true);
        }
        assert!(!route.authorize(&take, now));
        route.receive(Event::Submitted {
            ticket: 11,
            source: login_target(),
        });
        assert!(matches!(
            route.events.pop(),
            Some(Event::Submitted { ticket: 11, .. })
        ));
        route.receive(values(11, Role::CurrentPassword));
        assert!(route.events.is_empty());
        assert!(!other.authorize(&take, now));
        assert!(!route.authorize(&Command::Take { ticket: 12 }, now));
        assert!(!route.authorize(&Command::InspectUsername { ticket: 11 }, now));
        assert!(route.authorize(&take, now));
        route.receive(values(11, Role::CurrentPassword));
        assert!(route.events.is_empty());
        assert!(!route.authorize(&take, now));
        assert!(route.dispatch(&take));
        assert!(!route.dispatch(&take));
        route.receive(values(12, Role::CurrentPassword));
        assert!(route.events.is_empty());
        route.receive(values(11, Role::CurrentPassword));
        assert!(matches!(
            route.events.pop(),
            Some(Event::Values { ticket: 11, .. })
        ));
        route.receive(values(11, Role::CurrentPassword));
        route.receive(Event::Submitted {
            ticket: 11,
            source: login_target(),
        });
        assert!(route.events.is_empty());
        assert!(!route.authorize(&take, now));
    }

    #[test]
    fn a_disabled_watch_wrong_document_or_wrong_role_never_releases_values() {
        let mut route = Route::default();
        let take = Command::Take { ticket: 9 };
        for mode in 0..6 {
            observe(&mut route, mode != 0);
            let mut source = login_target();
            match mode {
                1 => source.document.generation = 3,
                2 => source.document.frame_id = 1,
                3 => source.fields[1].role = Role::Code,
                4 => source.purpose = Purpose::Change,
                5 => route.capabilities.submits = false,
                _ => (),
            }
            route.receive(Event::Submitted { ticket: 9, source });
            assert!(route.events.is_empty());
            assert!(!route.authorize(&take, Instant::now()));
        }
        observe(&mut route, true);
        route.receive(Event::Submitted {
            ticket: 9,
            source: login_target(),
        });
        route.events.clear();
        assert!(route.authorize(&take, Instant::now()));
        assert!(route.dispatch(&take));
        route.receive(values(9, Role::NewPassword));
        route.receive(values(9, Role::CurrentPassword));
        assert!(route.events.is_empty());
    }

    #[test]
    fn revocation_wipes_the_offer_and_any_unread_reply() {
        let take = Command::Take { ticket: 9 };
        for when in 0..3 {
            for drop in [false, true] {
                let mut route = Route::default();
                observe(&mut route, true);
                route.receive(Event::Submitted {
                    ticket: 9,
                    source: login_target(),
                });
                let now = Instant::now();
                assert!(!route.authorize(&take, now + Duration::from_secs(121)));
                assert!(route.authorize(&take, now));
                if when >= 1 {
                    assert!(route.dispatch(&take));
                }
                if when == 2 {
                    route.receive(values(9, Role::CurrentPassword));
                }
                if drop {
                    assert!(route.authorize(&Command::Drop { ticket: 9 }, now));
                } else {
                    route.invalidate();
                }
                assert!(!route.dispatch(&take));
                route.receive(values(9, Role::CurrentPassword));
                assert!(route.events.is_empty());
            }
        }
    }

    #[test]
    fn manual_save_is_bound_to_the_focused_form_through_capture() {
        let mut route = Route::default();
        observe(&mut route, false);
        let source = login_target();
        let capture = Command::Capture {
            ticket: 4,
            target: source.clone(),
        };
        let take = Command::Take { ticket: 4 };
        let now = Instant::now();
        assert!(!route.authorize(&capture, now));
        route.receive(Event::Forms {
            document: source.document.clone(),
            revision: source.revision,
            forms: vec![Form {
                id: source.id,
                purpose: source.purpose,
                fields: source.fields.clone(),
                focused: Some(2),
            }],
            overflow: false,
        });
        assert!(route.authorize(&capture, now));
        assert!(route.dispatch(&capture));
        let mut wrong = source.clone();
        wrong.id += 1;
        route.receive(Event::Submitted {
            ticket: 4,
            source: wrong,
        });
        assert!(!route.authorize(&take, now));
        route.receive(Event::Submitted { ticket: 4, source });
        assert!(route.authorize(&take, now));
        assert!(route.dispatch(&take));
        route.receive(values(4, Role::CurrentPassword));
        assert!(matches!(route.events.pop(), Some(Event::Values { .. })));
    }
}
