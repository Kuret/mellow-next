//! A manual window close affects the pages of every Space in the window.
//! A manual Lock Space affects the pages of the isolated Space in front.
//! Lock, suspension and deactivation of a protected Space still take priority.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Window,
    Space,
}

impl Target {
    fn question(self) -> &'static str {
        match self {
            Self::Window => "Close this window?",
            Self::Space => "Lock this Space?",
        }
    }

    fn confirm(self) -> &'static str {
        match self {
            Self::Window => "Close window",
            Self::Space => "Lock Space",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Risk {
    local: bool,
    download: bool,
}

impl Risk {
    fn add(&mut self, pages: &HashMap<String, Page>, saving: bool) {
        self.download |= saving;
        for (id, page) in pages {
            self.local |= if id == preview::KEY {
                page.guard_edits()
            } else {
                // A clean Previous page only preserves a local back stack.
                page.needs_recovery() || (page.document.detached() && !page.document.was_replaced())
            };
            self.download |= page.download.as_ref().is_some_and(|d| !d.offered());
        }
    }

    fn reason(self, target: Target) -> Option<&'static str> {
        match (target, self.local, self.download) {
            (Target::Window, true, true) => Some(
                "You’ll lose unsaved edits and local page copies across this window’s Spaces. Downloads in progress will stop.",
            ),
            (Target::Window, true, false) => Some(
                "You’ll lose unsaved edits and local page copies across this window’s Spaces. Your tabs stay in the sidebar.",
            ),
            (Target::Window, false, true) => {
                Some("Closing this window stops downloads in progress.")
            }
            (Target::Space, true, true) => Some(
                "Locking closes all pages in this Space. You’ll lose unsaved edits and local page copies. Downloads in progress will stop.",
            ),
            (Target::Space, true, false) => Some(
                "Locking closes all pages in this Space. You’ll lose unsaved edits and local page copies. Your tabs stay in the Space.",
            ),
            (Target::Space, false, true) => Some("Locking this Space stops downloads in progress."),
            _ => None,
        }
    }
}

pub(super) struct Review {
    target: Target,
    risk: Risk,
    discard: bool,
}

impl Browser {
    /// What the Space in front would lose. A lock leaves parked Spaces and
    /// a browser update alone.
    fn space_risk(&self) -> Risk {
        let mut risk = Risk::default();
        risk.add(&self.pages, self.files.pending());
        risk.local |= self.rules_changed();
        risk.local |= self.linked.as_ref().is_some_and(|s| s.edited);
        risk
    }

    fn risk(&self) -> Risk {
        let mut risk = self.space_risk();
        risk.download |= self.updates.saving();
        for space in self.parked.values() {
            risk.add(&space.pages, space.files.pending());
        }
        risk
    }

    fn risk_for(&self, target: Target) -> Risk {
        match target {
            Target::Window => self.risk(),
            Target::Space => self.space_risk(),
        }
    }

    fn review(&mut self, target: Target, risk: Risk, w: &mut Window, cx: &mut Cx) {
        self.pause_comparison();
        self.closing = Some(Review {
            target,
            risk,
            discard: false,
        });
        self.switcher = None;
        self.field.dragging = false;
        self.focus.focus(w, cx);
        cx.notify();
    }

    /// Only **Lock Space** and its shortcut ask. Expiry, lost focus, a
    /// device lock and a revoked key call `close_partition` directly, which
    /// also dismisses this question.
    pub(super) fn request_lock(&mut self, w: &mut Window, cx: &mut Cx) {
        let risk = self.space_risk();
        if risk.reason(Target::Space).is_none() {
            self.close_partition(cx);
        } else if self.closing.is_none() {
            self.review(Target::Space, risk, w, cx);
        }
    }

    /// The question names the Space in front. Withdraw it when another
    /// Space takes its place.
    pub(super) fn forget_lock_review(&mut self) {
        if matches!(&self.closing, Some(review) if review.target == Target::Space) {
            self.closing = None;
        }
    }

    pub(super) fn closing_question(&self) -> Option<&'static str> {
        self.closing.as_ref().map(|review| review.target.question())
    }

    pub(super) fn guard_close(&self, window: &Window, cx: &Cx) {
        let entity = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            entity
                .update(cx, |this, cx| this.allow_close(w, cx))
                .unwrap_or(true)
        });
    }

    fn allow_close(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if self.field.saving {
            return false;
        }
        let risk = self.risk();
        if self.closing.is_none() && risk.reason(Target::Window).is_none() {
            return true;
        }
        if self.closing.is_none() {
            self.review(Target::Window, risk, w, cx);
        }
        false
    }

    pub(super) fn request_close(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.allow_close(w, cx) {
            self.exit_window(w, cx);
        }
    }

    fn exit_window(&mut self, w: &mut Window, _cx: &mut Cx) {
        if let Some(root) = self.ordinary_core() {
            let _ = root.lock_protected_spaces();
        }
        w.remove_window();
    }

    fn answer_close(&mut self, discard: bool, w: &mut Window, cx: &mut Cx) {
        let Some(review) = self.closing.take() else {
            return;
        };
        if discard {
            let target = review.target;
            let risk = self.risk_for(target);
            // The helper may have reported an edit or started a download
            // while this prompt was visible. Show the new warning first.
            if risk != review.risk && risk.reason(target).is_some() {
                self.pause_comparison();
                self.closing = Some(Review {
                    target,
                    risk,
                    discard: false,
                });
            } else {
                match target {
                    Target::Window => self.exit_window(w, cx),
                    Target::Space => self.close_partition(cx),
                }
                return;
            }
        }
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(super) fn close_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        cx.stop_propagation();
        if event.is_held {
            return;
        }
        let Some(review) = self.closing.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "escape" => self.answer_close(false, w, cx),
            "enter" | "space" => {
                let discard = review.discard;
                self.answer_close(discard, w, cx);
            }
            key @ ("left" | "right" | "tab") => {
                review.discard = if key == "tab" {
                    !review.discard
                } else {
                    key == "right"
                };
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn close_view(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let review = self.closing.as_ref()?;
        let question = review.target.question();
        let reason = review.risk.reason(review.target)?;
        let p = self.theme;
        let mut actions = hbox().justify_end().gap(px(8.));
        for (close, label) in [(false, "Keep browsing"), (true, review.target.confirm())] {
            let focused = review.discard == close;
            let color = if close { p.danger } else { p.accent };
            actions = actions.child(
                div()
                    .p(px(2.))
                    .rounded(px(11.))
                    .border_1()
                    .border_color(if focused { color } else { rgba(0) })
                    .child(
                        center()
                            .id(label)
                            .role(Role::Button)
                            .aria_label(label)
                            .when(focused, |el| el.aria_active_descendant())
                            .cursor_pointer()
                            .rounded(px(8.))
                            .h(px(33.))
                            .px(px(15.))
                            .bg(if close { p.field } else { p.accent })
                            .text_color(if close { p.danger } else { p.panel })
                            .font_weight(FontWeight::MEDIUM)
                            .hover(|s| s.opacity(0.82))
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.answer_close(close, w, cx)),
                            )
                            .child(label),
                    ),
            );
        }
        let card = popup_card(p)
            .id("close-window-confirmation")
            .role(Role::Dialog)
            .aria_label(format!("{question} {reason}"))
            .w(px(390.))
            .max_w_full()
            .p(px(20.))
            .gap(px(13.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(question),
            )
            .child(
                div()
                    .text_color(p.sub)
                    .line_height(px(20.))
                    .whitespace_normal()
                    .child(reason),
            )
            .child(actions.mt(px(3.)));
        Some(
            center()
                .id("close-window-layer")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x0d102365))
                .p(px(12.))
                .child(card),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Risk, Target};

    fn risk(local: bool, download: bool) -> Risk {
        Risk { local, download }
    }

    #[test]
    fn a_clean_space_locks_without_a_question() {
        assert_eq!(risk(false, false).reason(Target::Space), None);
        assert_eq!(risk(false, false).reason(Target::Window), None);
    }

    #[test]
    fn a_lock_question_names_the_space_and_what_it_would_lose() {
        for (local, download) in [(true, false), (false, true), (true, true)] {
            let reason = risk(local, download).reason(Target::Space).unwrap();
            assert!(reason.contains("Space"), "{reason}");
            assert!(!reason.contains("window"), "{reason}");
            assert_eq!(reason.contains("edits"), local, "{reason}");
            assert_eq!(reason.contains("ownloads"), download, "{reason}");
            let closing = risk(local, download).reason(Target::Window).unwrap();
            assert!(closing.contains("window"), "{closing}");
        }
        assert_eq!(Target::Space.question(), "Lock this Space?");
        assert_eq!(Target::Space.confirm(), "Lock Space");
        assert_ne!(Target::Space.question(), Target::Window.question());
    }
}
