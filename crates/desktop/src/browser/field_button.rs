//! A 1Password button on the focused sign-in field. The browser draws it
//! over the pane. Nothing is added to the page, and a press only opens the
//! login panel, which checks the Space, the document and the field again.
//!
//! The button learns about fields from the background form watch. It starts
//! no watch of its own and sends nothing to a page or to 1Password.
// Nothing reports a field until the background watch passes its events on.
#![cfg_attr(not(test), allow(dead_code))]
use super::*;
use mellow_desktop::page::LoginTarget;
use mellow_host::forms::{Document, Event, FieldBox, Form};

mod place;
#[cfg(test)]
mod tests;

const LABEL: &str = "Fill from 1Password";

/// A page can move its field under the pointer. A press counts only after
/// the button has stayed where it is for this long.
const SETTLE: Duration = Duration::from_millis(350);

#[derive(Default)]
pub(super) struct FieldButton {
    watch: Option<Watched>,
    /// Changes with every move, so a press belongs to one place.
    serial: u64,
}

struct Watched {
    tab: String,
    generation: u64,
    anchor: LoginTarget,
    fill: bool,
    focus: Option<Focus>,
    place: Option<(FieldBox, Instant)>,
}

#[derive(PartialEq, Eq)]
struct Focus {
    document: Document,
    revision: u64,
    field: u64,
}

impl Focus {
    /// One focused field in one form of the top document.
    fn of(
        document: &Document,
        revision: u64,
        forms: &[Form],
        overflow: bool,
        origin: &str,
    ) -> Option<Self> {
        if overflow || !document.top_level() || document.origin != origin {
            return None;
        }
        let mut focused = forms.iter().filter_map(|form| form.focused);
        let field = focused.next()?;
        focused.next().is_none().then(|| Self {
            document: document.clone(),
            revision,
            field,
        })
    }

    fn holds(&self, found: &FieldBox) -> bool {
        found.document == self.document
            && found.revision == self.revision
            && found.field == self.field
    }
}

impl Browser {
    /// The document the button may offer logins for, if the Space and the
    /// page allow the login panel and the page has the keyboard. While this
    /// is set, the background watch should report forms.
    pub(super) fn field_button_target(&self) -> Option<LoginTarget> {
        if !self.activated || !self.page_input_allowed() || self.typing.is_some() {
            return None;
        }
        let Some(Panel::Logins(anchor)) = self.native_menu() else {
            return None;
        };
        self.page()?.text_focus()?;
        Some(anchor)
    }

    /// The watch of `generation` ended, or its page can't be trusted.
    pub(super) fn stop_field_button(&mut self) -> bool {
        self.field_button.watch.take().is_some()
    }

    fn watched_field(&mut self, generation: u64) -> Option<&mut Watched> {
        let state = &self.field_button;
        if generation == 0
            || state
                .watch
                .as_ref()
                .is_some_and(|seen| generation < seen.generation)
        {
            return None;
        }
        if state
            .watch
            .as_ref()
            .is_none_or(|seen| seen.generation != generation)
        {
            self.field_button.serial += 1;
            self.field_button.watch =
                self.page()
                    .and_then(|page| page.password_target())
                    .map(|anchor| Watched {
                        tab: self.active.clone(),
                        generation,
                        anchor,
                        fill: false,
                        focus: None,
                        place: None,
                    });
        }
        self.field_button.watch.as_mut()
    }

    /// An event of the background watch of `generation`, on the active tab.
    /// Returns whether the button may have changed.
    pub(super) fn field_button_event(&mut self, generation: u64, event: &Event) -> bool {
        let valid = event.valid();
        let Some(seen) = self.watched_field(generation) else {
            return false;
        };
        match event {
            Event::Capabilities(caps) => {
                let changed = seen.fill != caps.fill;
                seen.fill = caps.fill;
                changed
            }
            Event::Forms {
                document,
                revision,
                forms,
                overflow,
            } => {
                let focus = (valid && document.generation == generation)
                    .then(|| Focus::of(document, *revision, forms, *overflow, &seen.anchor.origin))
                    .flatten();
                if seen.focus == focus {
                    return false;
                }
                seen.focus = focus;
                self.field_button.serial += 1;
                true
            }
            _ => false,
        }
    }

    /// Where the adapter says the focused field is.
    pub(super) fn field_button_box(&mut self, generation: u64, found: FieldBox) -> bool {
        self.place_field_button(generation, found, Instant::now())
    }

    fn place_field_button(&mut self, generation: u64, found: FieldBox, now: Instant) -> bool {
        let Some(seen) = self.watched_field(generation) else {
            return false;
        };
        let trusted = found.valid()
            && found.document.generation == generation
            && found.document.top_level()
            && found.document.origin == seen.anchor.origin;
        let next = trusted.then_some(found);
        if seen.place.as_ref().map(|(held, _)| held) == next.as_ref() {
            return false;
        }
        seen.place = next.map(|found| (found, now));
        self.field_button.serial += 1;
        true
    }

    fn shown_field_button(&self) -> Option<(u64, Rect, &Watched)> {
        let seen = self.field_button.watch.as_ref()?;
        self.field_button_target()?;
        if seen.tab != self.active || !seen.fill || !self.page()?.accepts_passwords(&seen.anchor) {
            return None;
        }
        let (found, _) = seen.place.as_ref()?;
        if !seen.focus.as_ref()?.holds(found) {
            return None;
        }
        let (_, pane) = self
            .rectangles()
            .into_iter()
            .find(|(id, _)| *id == self.active)?;
        Some((self.field_button.serial, place::button(pane, found)?, seen))
    }

    fn press_field_button(&mut self, serial: u64, w: &mut Window, cx: &mut Cx) {
        let Some((current, _, seen)) = self.shown_field_button() else {
            return;
        };
        let settled = seen
            .place
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= SETTLE);
        if current != serial || !settled || !w.is_window_active() {
            return;
        }
        let anchor = seen.anchor.clone();
        self.run(Op::Menu(Panel::Logins(anchor)), w, cx);
    }

    pub(super) fn field_button(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let (serial, bounds, _) = self.shown_field_button()?;
        let p = self.theme;
        let side = f32::from(bounds.size.width);
        Some(
            place(bounds)
                .id("field-logins")
                .debug_selector(|| "field-logins".into())
                .role(Role::Button)
                .aria_label(LABEL)
                .tooltip(hint(LABEL))
                // The page must not see the pointer over its own field here.
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .bg(p.panel)
                .border_1()
                .border_color(p.line)
                .hover(|s| s.bg(p.hover).border_color(p.border))
                .active(|s| s.bg(p.line))
                .child(icon("key-round", (side - 6.).min(14.)).text_color(p.ink))
                .on_click(cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    this.press_field_button(serial, w, cx)
                })),
        )
    }
}
