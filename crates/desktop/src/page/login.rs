//! A sign-in ends when its browser command is dismissed. Dropping the
//! session frees the page for ordinary typing even if the tab is hidden.
use super::{Host, LoginTarget, Page, WebAction};
use std::num::NonZeroU32;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

pub struct SignIn {
    target: LoginTarget,
    active: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Guard {
    active: Weak<AtomicBool>,
    field: Option<NonZeroU32>,
    // After typing starts, only an explicit click or Tab can advance
    // the same sign-in to a different control.
    pinned: Option<NonZeroU32>,
}

impl Guard {
    fn start(&mut self, target: LoginTarget) -> SignIn {
        let active = Arc::new(AtomicBool::new(true));
        self.active = Arc::downgrade(&active);
        self.pinned = None;
        SignIn { target, active }
    }

    pub(super) fn interrupt(&self) {
        if let Some(active) = self.active.upgrade() {
            active.store(false, Ordering::Release);
        }
    }

    pub(super) fn field_changed(&mut self, field: Option<NonZeroU32>) {
        if self.pinned.is_some() && field != self.pinned {
            self.interrupt();
        }
        self.field = field;
    }

    pub(super) fn send(&mut self, host: &dyn Host, action: WebAction) {
        if action.keyboard_input()
            && let Some(active) = self.active.upgrade()
        {
            if !active.load(Ordering::Acquire) {
                return;
            }
            if self.field.is_none() && matches!(action, WebAction::Key { down: false, .. }) {
                return;
            }
            match action {
                WebAction::Key {
                    code: 9,
                    down: true,
                    ..
                } => self.pinned = None,
                WebAction::Key { down: false, .. } => {}
                _ => self.pinned = self.field,
            }
            if !self.field.is_some_and(|id| host.sign_in(id, action)) {
                self.interrupt();
            }
            return;
        }
        if matches!(
            action,
            WebAction::Click { down: true, .. } | WebAction::Assist { .. }
        ) {
            self.pinned = None;
        }
        host.web(action);
    }
}

impl Page {
    pub fn begin_login(&mut self, target: LoginTarget) -> Option<SignIn> {
        target
            .matches(&self.context, &self.login_origin()?)
            .then(|| self.sign_in.start(target))
    }

    pub fn accepts_login(&self, session: &SignIn) -> bool {
        session.active.load(Ordering::Acquire)
            && self.sign_in.active.ptr_eq(&Arc::downgrade(&session.active))
            && self
                .login_origin()
                .is_some_and(|origin| session.target.matches(&self.context, &origin))
    }

    pub fn has_login_field(&self) -> bool {
        self.sign_in.field.is_some()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Sink {
        plain: Cell<usize>,
        guarded: Cell<usize>,
    }

    impl Host for Sink {
        fn web(&self, action: WebAction) {
            if action.keyboard_input() {
                self.plain.set(self.plain.get() + 1);
            }
        }
        fn sign_in(&self, _: NonZeroU32, _: WebAction) -> bool {
            self.guarded.set(self.guarded.get() + 1);
            true
        }
        fn frozen(&self) -> bool {
            false
        }
        fn freeze(&self, _: bool) {}
        fn stop(&self) {}
        fn send(&mut self, _: mellow_host::Input) {}
        fn take_frame(&self) -> Option<mellow_host::Frame> {
            None
        }
        fn error(&self) -> Option<String> {
            None
        }
    }

    fn start(guard: &mut Guard) -> SignIn {
        guard.start(LoginTarget::new(
            &Arc::new(()),
            "https://example.test".into(),
        ))
    }

    #[test]
    fn only_a_user_can_move_an_entry_to_a_second_field() {
        let sink = Sink::default();
        for action in [
            None,
            Some(WebAction::Click {
                button: mellow_host::Button::Left,
                down: true,
                count: 1,
                modifiers: 0,
            }),
            Some(WebAction::Key {
                code: 9,
                down: true,
                modifiers: 0,
                text: String::new(),
            }),
        ] {
            let mut guard = Guard::default();
            let session = start(&mut guard);
            guard.field_changed(NonZeroU32::new(1));
            guard.send(&sink, WebAction::Text("x".into()));
            let explicit = action.is_some();
            if let Some(action) = action {
                guard.send(&sink, action);
            }
            guard.field_changed(None);
            guard.field_changed(NonZeroU32::new(2));
            assert_eq!(session.active.load(Ordering::Acquire), explicit);
            let before = sink.guarded.get();
            guard.send(&sink, WebAction::Text("y".into()));
            assert_eq!(sink.guarded.get() - before, usize::from(explicit));
            assert_eq!(sink.plain.get(), 0);
        }
    }

    #[test]
    fn missing_focus_cannot_fall_back_to_ordinary_typing() {
        let mut guard = Guard::default();
        let sink = Sink::default();
        let session = start(&mut guard);
        guard.send(&sink, WebAction::Paste("x".into()));
        guard.field_changed(NonZeroU32::new(2));
        guard.send(&sink, WebAction::Text("y".into()));
        assert!(!session.active.load(Ordering::Acquire));
        assert_eq!((sink.plain.get(), sink.guarded.get()), (0, 0));
        drop(session);
        guard.send(&sink, WebAction::Text("z".into()));
        assert_eq!(sink.plain.get(), 1);
    }
}
