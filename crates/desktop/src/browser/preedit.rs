//! A single platform input handler serves different targets over time.
//! Keep just the transaction identity and UTF-16 offsets across callbacks.
//! In particular an IME result from a closed password prompt, split pane
//! or Finder must never be treated as a fresh keystroke for another one.
use super::*;
use std::{cell::RefCell, ops::Range, rc::Rc, sync::Weak};

#[derive(Clone, Default)]
pub(super) struct Composition(Rc<RefCell<Option<Mark>>>);

struct Mark {
    target: Weak<()>,
    selection: Range<usize>,
    len: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ResultKind {
    Plain,
    Commit,
    Stale,
}

impl Composition {
    pub fn pending(&self) -> bool {
        self.0.borrow().is_some()
    }

    fn selection(&self, current: Weak<()>) -> Option<(Range<usize>, usize)> {
        let state = self.0.borrow();
        let mark = state.as_ref()?;
        mark.target
            .ptr_eq(&current)
            .then(|| (mark.selection.clone(), mark.len))
    }

    pub fn begin(&self, target: Weak<()>, selection: Range<usize>, len: usize) -> Option<bool> {
        let mut state = self.0.borrow_mut();
        if target.strong_count() == 0 || state.as_ref().is_some_and(|m| !m.target.ptr_eq(&target)) {
            return None;
        }
        let initial = state.is_none();
        *state = Some(Mark {
            target,
            selection,
            len,
        });
        Some(initial)
    }

    pub fn finish(&self, target: Option<Weak<()>>) -> ResultKind {
        match self.0.take() {
            None => ResultKind::Plain,
            Some(mark)
                if target.is_some_and(|id| id.strong_count() != 0 && id.ptr_eq(&mark.target)) =>
            {
                ResultKind::Commit
            }
            _ => ResultKind::Stale,
        }
    }

    // Consume a late result once, even if the old tab becomes active again.
    pub fn abandon(&self, current: Option<&Weak<()>>) -> Option<Weak<()>> {
        let mut state = self.0.borrow_mut();
        let mark = state.as_mut()?;
        if current.is_some_and(|id| id.ptr_eq(&mark.target)) || mark.target.ptr_eq(&Weak::new()) {
            return None;
        }
        mark.selection = 0..0;
        mark.len = 0;
        Some(std::mem::take(&mut mark.target))
    }

    /// Own the platform's current composition without a target. Its result
    /// is stale once, wherever the focus is by then.
    pub fn refuse(&self) {
        *self.0.borrow_mut() = Some(Mark {
            target: Weak::new(),
            selection: 0..0,
            len: 0,
        });
    }

    fn abandoned(&self) -> bool {
        self.0
            .borrow()
            .as_ref()
            .is_some_and(|m| m.target.strong_count() == 0)
    }
}

impl Browser {
    pub(super) fn page_input_allowed(&self) -> bool {
        self.question.is_none()
            && self.switcher.is_none()
            && self.picker.is_none()
            && self.editing.is_none()
            && self.gate.is_none()
            && self.menu.is_none()
            && self.closing.is_none()
            && self.blocker.migration.is_none()
            && !self.sidebar.locked
            && !self.importing
            && self.transfer.is_none()
            && !matches!(self.typing, Some(login::Typing::Paused))
    }

    pub(super) fn text_focus(&self) -> Option<&mellow_desktop::page::TextFocus> {
        if !self.page_input_allowed() {
            return None;
        }
        if let Some(scene) = &self.linked {
            return scene.text_focus();
        }
        self.page()?.text_focus()
    }

    pub(super) fn input_target(&self) -> Option<Weak<()>> {
        if self.closing.is_some() || self.blocker.migration.is_some() {
            return None;
        }
        if let Some(gate) = &self.gate {
            return Some(gate.input_target());
        }
        if self.editing.is_some() || self.question_input() {
            return Some(Arc::downgrade(&self.field.session));
        }
        Some(self.text_focus()?.session())
    }

    pub(super) fn page_preedit(&self) -> Option<(Range<usize>, usize)> {
        self.composition.selection(self.text_focus()?.session())
    }

    pub(super) fn review_composition(&self, w: &Window) {
        if !self.composition.pending() {
            return;
        }
        let current = w.is_window_active().then(|| self.input_target()).flatten();
        if let Some(old) = self.composition.abandon(current.as_ref()) {
            for page in self.pages.values() {
                page.cancel_composition(&old);
            }
            if let Some(scene) = &self.linked {
                scene.cancel_composition(&old);
            }
        }
    }

    pub(super) fn composing_key(&self, event: &KeyDownEvent, w: &Window) -> bool {
        self.review_composition(w);
        let key = &event.keystroke;
        // Wayland delivers a one-byte IME commit as an ordinary keydown.
        // Even a late one must reach the ownership check in the text
        // callback. Clearing the owner here would turn it into a fresh key.
        self.composition.pending()
            && (!self.composition.abandoned() || key.key_char.is_some())
            && !key.modifiers.control
            && !key.modifiers.platform
            && !key.modifiers.alt
            && (key.key_char.is_some()
                || matches!(
                    key.key.as_str(),
                    "enter"
                        | "return"
                        | "tab"
                        | "backspace"
                        | "delete"
                        | "left"
                        | "right"
                        | "up"
                        | "down"
                        | "space"
                        | "escape"
                ))
    }

    pub(super) fn compose_page(&mut self, action: Web, w: &Window, cx: &mut Cx) {
        if let Some(scene) = self.linked.as_mut() {
            scene.char_key = None;
            scene.keyboard(action);
        } else if let Some(page) = self.page_mut() {
            page.char_key = None;
            page.action(action);
        }
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Composition, ResultKind};
    #[test]
    fn preedit_keeps_only_the_current_target_and_offsets() {
        let ime = Composition::default();
        let page = Arc::new(());
        let target = || Arc::downgrade(&page);
        assert_eq!(ime.finish(Some(target())), ResultKind::Plain);
        assert_eq!(ime.begin(target(), 1..1, 1), Some(true));
        assert_eq!(ime.begin(target(), 0..3, 5), Some(false));
        assert_eq!(ime.selection(target()), Some((0..3, 5)));
        assert_eq!(ime.finish(Some(target())), ResultKind::Commit);
        assert!(!ime.pending());
    }

    #[test]
    fn late_results_never_follow_focus_to_a_password_prompt_or_back_to_a_page() {
        let page = Arc::new(());
        let password = Arc::new(());
        let ime = Composition::default();
        let gate = ime.clone();
        assert_eq!(ime.begin(Arc::downgrade(&page), 1..1, 1), Some(true));
        assert_eq!(gate.begin(Arc::downgrade(&password), 2..2, 2), None);
        assert!(gate.selection(Arc::downgrade(&password)).is_none());
        assert_eq!(
            gate.finish(Some(Arc::downgrade(&password))),
            ResultKind::Stale
        );
        gate.begin(Arc::downgrade(&password), 1..1, 1);
        drop(password);
        assert_eq!(ime.finish(Some(Arc::downgrade(&page))), ResultKind::Stale);
        ime.begin(Arc::downgrade(&page), 1..1, 1);
        assert!(ime.abandon(None).is_some());
        assert!(ime.abandoned());
        assert_eq!(ime.finish(Some(Arc::downgrade(&page))), ResultKind::Stale);
    }
}
