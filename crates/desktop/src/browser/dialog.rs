//! One local page question occupies the canvas. The sidebar, system window
//! controls and keyboard shortcuts remain available throughout.
use super::*;
use mellow_host::{DialogKind, PageDialog};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Field,
    Cancel,
    Accept,
}

pub(super) struct Question {
    tab: String,
    ticket: u64,
    kind: DialogKind,
    focus: Target,
    opened: Instant,
}

impl Question {
    fn targets(kind: DialogKind) -> &'static [Target] {
        match kind {
            DialogKind::Alert => &[Target::Accept],
            DialogKind::Confirm => &[Target::Cancel, Target::Accept],
            DialogKind::Prompt => &[Target::Field, Target::Cancel, Target::Accept],
        }
    }

    fn cycle(&mut self, back: bool) {
        let options = Self::targets(self.kind);
        let old = options
            .iter()
            .position(|&x| x == self.focus)
            .unwrap_or_default();
        let delta = if back { options.len() - 1 } else { 1 };
        self.focus = options[(old + delta) % options.len()];
    }

    fn can_submit(&self, held: bool) -> bool {
        // Guard against the keypress that triggered the site request.
        !held && self.opened.elapsed() >= Duration::from_millis(250)
    }
}

impl Browser {
    pub(super) fn question_input(&self) -> bool {
        self.question
            .as_ref()
            .is_some_and(|q| q.focus == Target::Field)
    }

    pub(super) fn focus_answer(&mut self) {
        if let Some(q) = self.question.as_mut()
            && q.kind == DialogKind::Prompt
        {
            q.focus = Target::Field;
        }
    }

    pub(super) fn sync_question(&mut self) -> bool {
        let ticket = self.page().and_then(Page::pending_dialog).map(|p| p.0);
        let mut changed = false;
        if let Some(q) = &self.question {
            if ticket == Some(q.ticket) && q.tab == self.active {
                return false;
            }
            self.cancel_question();
            changed = true;
        }
        let Some((ticket, request)) = self.page().and_then(Page::pending_dialog) else {
            return changed;
        };
        if self.editing.is_some()
            || self.switcher.is_some()
            || self.picker.is_some()
            || self.menu.is_some()
            || self.sidebar.locked
            || self.preview.is_some()
            || self.importing
            || self.transfer.is_some()
            || self.gate.is_some()
            || self.resize.is_some()
            || self.mouse_page.is_some()
        {
            if let Some(page) = self.page_mut() {
                page.answer_dialog(ticket, None);
            }
            return changed;
        }
        let kind = request.kind;
        let line = Line::new(&request.initial);
        self.field = Default::default();
        self.field.line = line;
        self.question = Some(Question {
            ticket,
            tab: self.active.clone(),
            kind,
            focus: Question::targets(kind)[0],
            opened: Instant::now(),
        });
        self.edge = None;
        self.peek = false;
        true
    }

    pub(super) fn cancel_question(&mut self) {
        if let Some(q) = self.question.take() {
            self.field = Default::default();
            if let Some(page) = self.pages.get_mut(&q.tab) {
                page.answer_dialog(q.ticket, None);
            }
        }
    }

    fn finish_question(&mut self, ticket: u64, accept: bool, w: &mut Window, cx: &mut Cx) {
        let Some(q) = &self.question else { return };
        if q.ticket != ticket {
            return;
        }
        if accept && (!q.can_submit(false) || !mellow_address::dialog_value(self.field.line.text()))
        {
            return;
        }
        let value = accept.then(|| self.field.line.text().to_owned());
        if let Some(page) = self.page_mut() {
            page.answer_dialog(ticket, value);
        }
        self.cancel_question();
        w.notify_text_input_changed(&self.focus);
        cx.notify();
        cx.stop_propagation();
    }

    pub(super) fn question_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let Some(q) = &mut self.question else {
            return;
        };
        let ticket = q.ticket;
        let k = &e.keystroke;
        if self.field.line.mark().is_some() {
            return;
        }
        match k.key.as_str() {
            "escape" => self.finish_question(ticket, false, w, cx),
            "enter" | "space" if k.key == "enter" || q.focus != Target::Field => {
                if q.can_submit(e.is_held) {
                    let accept = q.focus != Target::Cancel;
                    self.finish_question(ticket, accept, w, cx);
                }
            }
            "tab" => {
                q.cycle(k.modifiers.shift);
                w.notify_text_input_changed(&self.focus);
                cx.notify();
            }
            _ if q.focus == Target::Field => {
                if !self.field_key(k, w, cx) {
                    return;
                }
            }
            _ => {}
        }
        cx.stop_propagation();
    }

    pub(super) fn question_view(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let q = self.question.as_ref()?;
        let (ticket, dialog) = self.page()?.pending_dialog()?;
        if ticket != q.ticket {
            return None;
        }
        let p = self.theme;
        let accept = dialog.kind == DialogKind::Alert
            || mellow_address::dialog_value(self.field.line.text());
        let width = (f32::from(self.content.size.width) - 32.).clamp(196., 432.);
        let maximum = (f32::from(self.content.size.height) - 224.).clamp(38., 210.);
        let mut controls = hbox().justify_end().gap(px(8.));
        for &target in Question::targets(q.kind) {
            if target == Target::Field {
                continue;
            }
            let primary = target == Target::Accept;
            let name = if primary { "OK" } else { "Cancel" };
            let bg = if primary { p.accent } else { p.field };
            let button = center()
                .id(name)
                .role(Role::Button)
                .aria_label(name)
                .min_w(px(76.))
                .h(px(32.))
                .px(px(15.))
                .rounded(px(8.))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if primary { p.panel } else { p.ink })
                .bg(bg)
                .when(primary && !accept, |b| b.opacity(0.45))
                .when(!primary || accept, |b| {
                    b.cursor_pointer()
                        .hover(|b| b.opacity(0.85))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.finish_question(ticket, primary, w, cx)
                        }))
                })
                .child(name);
            controls = controls.child(
                div()
                    .p(px(2.))
                    .rounded(px(11.))
                    .border_1()
                    .border_color(if q.focus == target { p.accent } else { rgba(0) })
                    .child(button),
            );
        }
        let mut card = popup_card(p)
            .id("site-question")
            .role(Role::Dialog)
            .aria_label(format!("Website message from {}", dialog.origin))
            .occlude()
            .w(px(width))
            .p(px(18.))
            .gap(px(14.))
            .child(origin(dialog, p))
            .child(
                div()
                    .id(("site-message", ticket))
                    .max_h(px(maximum))
                    .overflow_y_scroll()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .whitespace_normal()
                    .child(dialog.message.clone()),
            );
        if q.kind == DialogKind::Prompt {
            card = card.child(
                hbox()
                    .w_full()
                    .h(px(39.))
                    .px(px(10.))
                    .rounded(px(9.))
                    .bg(p.field)
                    .border_1()
                    .border_color(if !accept {
                        p.danger
                    } else if self.question_input() {
                        p.accent
                    } else {
                        p.line
                    })
                    .child(self.text_field("Your reply", 14., cx)),
            );
            if !accept {
                card = card.child(caption("Replies can contain up to 4,096 bytes.", p.danger));
            }
        }
        Some(
            place(self.content)
                .id("site-question-layer")
                .flex()
                .justify_center()
                .items_center()
                .occlude()
                .rounded(px(11.))
                .bg(rgba(0x0d102352))
                .child(card.child(controls)),
        )
    }
}

fn origin(dialog: &PageDialog, p: Theme) -> Div {
    vbox()
        .gap(px(6.))
        .child(
            hbox()
                .gap(px(7.))
                .text_color(p.accent)
                .child(icon("globe", 15.).text_color(p.accent))
                .child(caption("Website message", p.accent)),
        )
        .child(
            div()
                .whitespace_normal()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(dialog.origin.clone()),
        )
        .child(div().mt(px(6.)).h(px(1.)).bg(p.line))
}

#[cfg(test)]
mod tests {
    use super::{DialogKind, Duration, Instant, Question, Target};
    #[test]
    fn confirmations_start_on_cancel_and_never_accept_a_held_key() {
        let mut q = Question {
            tab: String::new(),
            ticket: 1,
            kind: DialogKind::Confirm,
            focus: Question::targets(DialogKind::Confirm)[0],
            opened: Instant::now(),
        };
        assert_eq!(q.focus, Target::Cancel);
        assert!(!q.can_submit(false));
        q.opened -= Duration::from_secs(1);
        assert!(!q.can_submit(true));
        assert!(q.can_submit(false));
        q.cycle(false);
        assert_eq!(q.focus, Target::Accept);
        q.cycle(true);
        assert_eq!(q.focus, Target::Cancel);
        q.kind = DialogKind::Prompt;
        q.cycle(true);
        assert_eq!(q.focus, Target::Field);
        q.cycle(true);
        assert_eq!(q.focus, Target::Accept);
    }
}
