//! A manual window close affects the pages of every Space in the window.
//! Lock, suspension and deactivation of a protected Space still take priority.
use super::*;

const QUESTION: &str = "Close this window?";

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

    fn reason(self) -> Option<&'static str> {
        match (self.local, self.download) {
            (true, true) => Some(
                "You’ll lose unsaved edits and local page copies across this window’s Spaces. Downloads in progress will stop.",
            ),
            (true, false) => Some(
                "You’ll lose unsaved edits and local page copies across this window’s Spaces. Your tabs stay in the sidebar.",
            ),
            (false, true) => Some("Closing this window stops downloads in progress."),
            _ => None,
        }
    }
}

pub(super) struct Review {
    risk: Risk,
    discard: bool,
}

impl Browser {
    fn risk(&self) -> Risk {
        let mut risk = Risk::default();
        risk.add(&self.pages, self.files.pending() || self.updates.saving());
        risk.local |= self.linked.as_ref().is_some_and(|s| s.edited);
        for space in self.parked.values() {
            risk.add(&space.pages, space.files.pending());
        }
        risk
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
        let risk = self.risk();
        if self.closing.is_none() && risk.reason().is_none() {
            return true;
        }
        if self.closing.is_none() {
            self.pause_comparison();
            self.closing = Some(Review {
                risk,
                discard: false,
            });
            self.switcher = None;
            self.field.dragging = false;
            self.focus.focus(w, cx);
            cx.notify();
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
            let risk = self.risk();
            // The helper may have reported an edit or started a download
            // while this prompt was visible. Show the new warning first.
            if risk != review.risk && risk.reason().is_some() {
                self.pause_comparison();
                self.closing = Some(Review {
                    risk,
                    discard: false,
                });
            } else {
                self.exit_window(w, cx);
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
        let reason = review.risk.reason()?;
        let p = self.theme;
        let mut actions = hbox().justify_end().gap(px(8.));
        for (close, label) in [(false, "Keep browsing"), (true, "Close window")] {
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
            .aria_label(format!("{QUESTION} {reason}"))
            .w(px(390.))
            .max_w_full()
            .p(px(20.))
            .gap(px(13.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(QUESTION),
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
