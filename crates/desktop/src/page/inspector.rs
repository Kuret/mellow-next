use super::Page;
use mellow_host::{BlockerPanel, Host, InspectorCommand as Command, InspectorEvent as Event};

#[derive(Default)]
pub(super) struct Inspector {
    last: u32,
    active: Option<u32>,
    focused: bool,
}

impl Inspector {
    pub(super) fn active(&self) -> bool {
        self.active.is_some()
    }
    fn request(&mut self, host: &dyn Host, at: Option<(u32, u32)>) -> bool {
        if at.is_none() && self.active.is_some() {
            self.close(host);
            return true;
        }
        let id = self
            .active
            .unwrap_or_else(|| self.last.wrapping_add(1).max(1));
        if !host.inspect(id, Command::Open { at }) {
            return false;
        }
        self.last = id;
        self.active = Some(id);
        true
    }
    fn close(&mut self, host: &dyn Host) {
        self.focused = false;
        if let Some(id) = self.active.take() {
            host.inspect(id, Command::Close);
        }
    }
    pub(super) fn receive(&mut self, id: u32, event: Event) -> bool {
        if self.active != Some(id) || event == Event::Ready {
            return false;
        }
        if let Event::Focused(focused) = event {
            self.focused = focused;
            return false;
        }
        self.focused = false;
        self.active = None;
        event == Event::Unavailable
    }
}

impl Page {
    pub fn can_inspect(&self) -> bool {
        self.visible
            && !self.document.detached()
            && self.panel == BlockerPanel::Closed
            && self.host.as_ref().is_some_and(|host| host.can_inspect())
    }
    pub fn tools_focused(&self) -> bool {
        self.inspector.focused
    }
    pub fn inspecting(&self) -> bool {
        self.inspector.active.is_some()
    }
    pub fn inspect(&mut self, at: Option<(u32, u32)>) -> bool {
        if !self.can_inspect() {
            return false;
        }
        self.keep_current();
        if self.fullscreen.is_some() && matches!(self.engine, "WebKit" | "Gecko") {
            // F12 reveals an existing dock hidden by the video. Toggling
            // that dock closed here would leave the shortcut with no effect.
            self.leave_fullscreen();
            if self.inspecting() && at.is_none() {
                return true;
            }
        }
        self.host
            .as_deref()
            .is_some_and(|host| self.inspector.request(host, at))
    }
    pub(super) fn close_inspector(&mut self) {
        if let Some(host) = self.host.as_deref() {
            self.inspector.close(host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_host::{Frame, Input};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Capture(Mutex<Vec<(u32, Command)>>);
    impl Host for Capture {
        fn inspect(&self, id: u32, command: Command) -> bool {
            self.0.lock().unwrap().push((id, command));
            true
        }
        fn send(&mut self, _: Input) {}
        fn take_frame(&self) -> Option<Frame> {
            None
        }
        fn error(&self) -> Option<String> {
            None
        }
        fn frozen(&self) -> bool {
            false
        }
        fn freeze(&self, _: bool) {}
        fn stop(&self) {}
    }
    #[test]
    fn inspect_again_reuses_the_window_but_late_close_never_hides_its_successor() {
        let mut view = Inspector::default();
        let host = Capture::default();
        assert!(view.request(&host, None));
        let at = Some((23, 429));
        assert!(view.request(&host, at));
        assert!(view.request(&host, None));
        assert_eq!(view.active, None);
        assert!(view.request(&host, None));
        assert!(!view.receive(1, Event::Closed));
        assert!(!view.receive(1, Event::Focused(true)));
        assert!(!view.focused);
        assert!(!view.receive(2, Event::Focused(true)));
        assert!(view.focused);
        assert!(!view.receive(1, Event::Unavailable));
        assert_eq!(view.active, Some(2));
        assert!(view.receive(2, Event::Unavailable));
        assert!(!view.focused);
        assert_eq!(view.active, None);
        assert_eq!(
            *host.0.lock().unwrap(),
            [
                (1, Command::Open { at: None }),
                (1, Command::Open { at }),
                (1, Command::Close),
                (2, Command::Open { at: None })
            ]
        );
    }
}
