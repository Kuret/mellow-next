//! Bridge the existing Send host boundary to a strictly main-thread view.
//! Never send an AppKit object through a channel or keep one on the worker.
use mellow_host::{Frame, Host, Input, WebAction, WebEvent};
use std::{
    num::NonZeroU32,
    sync::{Arc, Mutex, MutexGuard},
};

const LIMIT: usize = 192;

#[derive(Debug, PartialEq)]
pub(super) enum Request {
    Web(WebAction),
    Pulse(NonZeroU32, bool),
    Hidden(bool),
}

#[derive(Default)]
struct Queue {
    requests: Vec<Request>,
    events: Vec<WebEvent>,
    error: Option<&'static str>,
    hidden: bool,
    closed: bool,
}

#[derive(Clone, Default)]
pub(super) struct Endpoint(Arc<Mutex<Queue>>);

struct Port {
    endpoint: Endpoint,
    saved: bool,
}

impl Endpoint {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub(super) fn host(&self, saved: bool) -> Box<dyn Host> {
        Box::new(Port {
            endpoint: self.clone(),
            saved,
        })
    }

    pub(super) fn drain(&self) -> Vec<Request> {
        std::mem::take(&mut self.queue().requests)
    }

    pub(super) fn fail(&self, reason: &'static str) {
        let mut q = self.queue();
        if !q.closed {
            q.error = Some(reason);
            q.closed = true;
            q.requests.clear();
        }
    }

    pub(super) fn event(&self, event: WebEvent) {
        if !event.valid() {
            return;
        }
        let mut q = self.queue();
        if q.closed {
            return;
        }
        if q.events.len() >= LIMIT {
            drop(q);
            self.fail("WebKit sent too many updates. Reload the page to try again.");
            return;
        }
        q.events.push(event);
    }

    fn send(&self, request: Request) {
        let mut q = self.queue();
        if q.closed {
            return;
        }
        if q.requests.len() >= LIMIT {
            drop(q);
            self.fail("WebKit couldn’t keep up. Reload the page to try again.");
            return;
        }
        if let Request::Hidden(hidden) = request {
            q.hidden = hidden;
        }
        q.requests.push(request);
    }
}

impl Host for Port {
    fn web(&self, action: WebAction) {
        // AppKit delivers keys and pointer input itself. Never replay
        // text via a shell event handler or retain a clipboard value.
        if matches!(
            action,
            WebAction::Load(_)
                | WebAction::Back
                | WebAction::Forward
                | WebAction::Stop
                | WebAction::Reload { .. }
                | WebAction::Zoom(_)
                | WebAction::Shield(_)
                | WebAction::Mute(_)
                | WebAction::Find { .. }
                | WebAction::ExitFullscreen
        ) && action.valid()
        {
            self.endpoint.send(Request::Web(action));
        }
    }

    fn send(&mut self, _: Input) {}

    fn pulse(&self, id: NonZeroU32, document: bool) {
        self.endpoint.send(Request::Pulse(id, document));
    }

    fn uses_saved_site_data(&self) -> bool {
        self.saved
    }

    fn has_pending_edit(&self) -> bool {
        self.endpoint
            .queue()
            .events
            .iter()
            .any(|e| matches!(e, WebEvent::Edited))
    }

    fn events(&self) -> Vec<WebEvent> {
        std::mem::take(&mut self.endpoint.queue().events)
    }

    fn take_frame(&self) -> Option<Frame> {
        None
    }

    fn error(&self) -> Option<String> {
        self.endpoint.queue().error.map(str::to_owned)
    }

    fn frozen(&self) -> bool {
        self.endpoint.queue().hidden
    }

    fn freeze(&self, hidden: bool) {
        self.endpoint.send(Request::Hidden(hidden));
    }

    fn stop(&self) {
        let mut q = self.endpoint.queue();
        q.closed = true;
        q.requests.clear();
        q.events.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_input_stays_in_appkit_but_page_commands_arrive_in_order() {
        let ui = Endpoint::default();
        let mut host = ui.host(true);
        assert!(host.uses_saved_site_data());
        assert!(host.take_frame().is_none());
        host.send(Input::Motion(1., 1.));
        host.web(WebAction::Paste("never forward this".into()));
        host.web(WebAction::Text("x".into()));
        host.web(WebAction::Back);
        host.freeze(true);
        assert!(host.frozen());
        host.pulse(NonZeroU32::MIN, false);
        assert_eq!(
            ui.drain(),
            [
                Request::Web(WebAction::Back),
                Request::Hidden(true),
                Request::Pulse(NonZeroU32::MIN, false),
            ]
        );
        assert!(ui.drain().is_empty());
    }
    #[test]
    fn edits_guard_a_close_before_the_next_render_tick() {
        let ui = Endpoint::default();
        let host = ui.host(false);
        assert!(!host.uses_saved_site_data());
        ui.event(WebEvent::Edited);
        ui.event(WebEvent::Address {
            url: "file:///etc/hosts".into(),
            share: true,
            same_document: false,
        });
        assert!(host.has_pending_edit());
        assert!(matches!(host.events().as_slice(), [WebEvent::Edited]));
        assert!(!host.has_pending_edit());
        host.web(WebAction::Forward);
        host.stop();
        ui.event(WebEvent::Edited);
        ui.fail("late callback");
        host.web(WebAction::Stop);
        assert!(host.events().is_empty() && ui.drain().is_empty());
        assert!(host.error().is_none());
    }
    #[test]
    fn an_overflow_is_terminal_and_cancels_pending_navigation() {
        for requests in [true, false] {
            let ui = Endpoint::default();
            let host = ui.host(false);
            for _ in 0..=LIMIT {
                if requests {
                    host.web(WebAction::Forward);
                } else {
                    ui.event(WebEvent::Blocked);
                }
            }
            assert!(host.error().is_some());
            assert!(ui.drain().is_empty());
            assert!(host.events().len() <= LIMIT);
        }
    }
}
