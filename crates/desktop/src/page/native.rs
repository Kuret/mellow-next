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
            self.fail("WebKit received too many commands. Reload the page to try again.");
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
                | WebAction::OpenStopped(_)
                | WebAction::Back
                | WebAction::Forward
                | WebAction::Stop
                | WebAction::Reload { .. }
                | WebAction::Zoom(_)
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

/// Observe document replacement at the delegate callback, then accept
/// history changes only while the same committed document is current.
/// A provisional URL must never reach sync, the title or the history log.
#[derive(Default)]
pub(super) struct Changes {
    address: Option<String>,
    title: Option<String>,
    loading: Option<(bool, bool, bool)>,
}

impl Changes {
    pub(super) fn committed(&mut self, port: &Endpoint, url: String) {
        // A fast reload can start and finish between two polls. Emit its
        // final state even if the previous document had identical controls.
        self.loading = None;
        self.address = Some(url.clone());
        self.title = None;
        port.event(WebEvent::Address {
            url,
            share: true,
            same_document: false,
        });
    }

    pub(super) fn has_document(&self) -> bool {
        self.address.is_some()
    }

    pub(super) fn observe(
        &mut self,
        port: &Endpoint,
        stable: Option<(String, Option<String>)>,
        progress: (bool, bool, bool),
    ) {
        let (running, back, forward) = progress;
        if !running
            && let Some((url, title)) = stable
            && self.has_document()
        {
            if self.address.as_ref() != Some(&url) {
                self.address = Some(url.clone());
                self.title = None;
                port.event(WebEvent::Address {
                    url: url.clone(),
                    share: true,
                    same_document: true,
                });
            }
            if self.title != title
                && let Some(title) = title
            {
                self.title = Some(title.clone());
                port.event(WebEvent::Title { url, title });
            }
        }
        if self.loading != Some(progress) {
            self.loading = Some(progress);
            port.event(WebEvent::Loading {
                running,
                back,
                forward,
            });
        }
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
        let stopped = WebAction::OpenStopped("https://stopped.test/".into());
        host.web(stopped.clone());
        host.freeze(true);
        assert!(host.frozen());
        host.pulse(NonZeroU32::MIN, false);
        assert_eq!(
            ui.drain(),
            [
                Request::Web(WebAction::Back),
                Request::Web(stopped),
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
    fn only_a_commit_can_begin_a_document_and_only_a_stable_view_can_rewrite_its_url() {
        let mut state = Changes::default();
        let ui = Endpoint::default();
        let host = ui.host(true);
        let a = "https://docs.example/main".to_owned();
        let b = "https://docs.example/edited".to_owned();
        let sample = || Some((b.clone(), Some("Manual".to_owned())));
        state.observe(&ui, sample(), (false, false, false));
        assert!(matches!(
            host.events().as_slice(),
            [WebEvent::Loading { .. }]
        ));
        state.committed(&ui, a.clone());
        ui.event(WebEvent::Edited);
        state.observe(&ui, sample(), (true, false, false));
        assert!(matches!(host.events().as_slice(), [
            WebEvent::Address{url,same_document:false,share:true}, WebEvent::Edited, WebEvent::Loading{running:true,..}
        ] if url == &a));
        state.observe(&ui, sample(), (false, true, false));
        state.observe(&ui, sample(), (false, true, false));
        assert!(matches!(host.events().as_slice(), [
            WebEvent::Address{url,same_document:true,share:true},
            WebEvent::Title{url:title_url,..}, WebEvent::Loading{running:false,back:true,..}
        ] if url == &b && title_url == &b));
        state.committed(&ui, b.clone());
        state.observe(&ui, sample(), (false, true, false));
        assert!(matches!(
            host.events().as_slice(),
            [
                WebEvent::Address {
                    same_document: false,
                    ..
                },
                WebEvent::Title { .. },
                WebEvent::Loading { running: false, .. }
            ]
        ));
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
                    ui.event(WebEvent::Refused);
                }
            }
            assert!(host.error().is_some());
            assert!(ui.drain().is_empty());
            assert!(host.events().len() <= LIMIT);
        }
    }
}
