//! Bind guarded keyboard input to the latest eligible focus in this view.
use super::{
    edits::focus::{BLUR, FIELD, RETAINED},
    *,
};
use std::num::NonZeroU32;

#[derive(Default)]
pub(super) struct Field {
    serial: u32,
    current: Option<NonZeroU32>,
}

impl Field {
    fn focus(&mut self, eligible: bool) -> Option<NonZeroU32> {
        self.current = None;
        if eligible && let Some(next) = self.serial.checked_add(1) {
            self.serial = next;
            self.current = NonZeroU32::new(next);
        }
        self.current
    }
}

impl State {
    pub(super) fn field_message(&self, frame: Option<&Frame>, message: &ProcessMessage) -> bool {
        if !self.web || self.tools.is_some() {
            return false;
        }
        let eligible = match CefString::from(&message.name()).to_string().as_str() {
            RETAINED if self.field.lock().unwrap().current.is_some() => return true,
            FIELD | RETAINED => frame.is_some_and(|f| f.is_valid() == 1 && f.is_main() == 1),
            BLUR => false,
            edits::WINDOW_GRIP => {
                if frame.is_some_and(|f| f.is_valid() == 1 && f.is_main() == 1)
                    && let Some(args) = message.argument_list()
                    && args.size() == 2
                    && (0..=10000).contains(&args.int(0))
                    && (0..=1000).contains(&args.int(1))
                {
                    self.emit(WebEvent::WindowGrip {
                        x: args.int(0) as u16,
                        y: args.int(1) as u16,
                    });
                }
                return true;
            }
            _ => return false,
        };
        self.focus_field(eligible);
        true
    }

    pub(super) fn focus_field(&self, eligible: bool) {
        let mut field = self.field.lock().unwrap();
        if field.current.is_some() || eligible {
            let current = field.focus(eligible);
            drop(field);
            self.emit(WebEvent::SignInField(current));
        }
    }

    pub(super) fn sign_in_focus(&self, browser: &Browser) -> Option<NonZeroU32> {
        let id = self.field.lock().unwrap().current?;
        self.accepts_field(id, browser).then_some(id)
    }

    pub(super) fn accepts_field(&self, field: NonZeroU32, browser: &Browser) -> bool {
        self.web
            && self.tools.is_none()
            && self.field.lock().unwrap().current == Some(field)
            && browser.is_loading() == 0
            && browser
                .focused_frame()
                .is_some_and(|f| f.is_valid() == 1 && f.is_main() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_changes_invalidate_deferred_input_even_on_the_same_document() {
        let mut field = Field::default();
        let initial = field.focus(true).unwrap();
        assert_ne!(field.focus(true), Some(initial));
        assert_eq!(field.focus(false), None);
        assert_ne!(field.focus(true), Some(initial));
        field.serial = u32::MAX;
        assert_eq!(field.focus(true), None);
    }
}
