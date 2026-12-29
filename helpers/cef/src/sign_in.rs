//! Bind guarded keyboard input to the latest eligible focus in this view.
//! Only native DOM metadata is inspected in the renderer. A child frame
//! can revoke a target but cannot grant itself access.
use super::*;
use std::num::NonZeroU32;

const FIELD: &str = "MellowFieldFocused";
const RETAINED: &str = "MellowFieldRetained";
const BLUR: &str = "MellowFieldCleared";

fn eligible(node: &Domnode) -> bool {
    node.is_form_control_element() == 1
        && matches!(
            node.form_control_element_type(),
            DomFormControlType::INPUT_TEXT
                | DomFormControlType::INPUT_EMAIL
                | DomFormControlType::INPUT_TELEPHONE
                | DomFormControlType::INPUT_PASSWORD
                | DomFormControlType::INPUT_NUMBER
        )
        && node.has_element_attribute(Some(&CefString::from("disabled"))) == 0
        && node.has_element_attribute(Some(&CefString::from("readonly"))) == 0
}

pub(super) fn focused(frame: &Frame, node: Option<&Domnode>) {
    let name = if frame.is_main() == 1 && node.is_some_and(eligible) {
        FIELD
    } else {
        BLUR
    };
    if let Some(mut message) = process_message_create(Some(&CefString::from(name))) {
        frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
    }
}

// Clicking the already focused field need not produce a focus callback.
// Check the current node from the renderer after a real mouse release.
wrap_domvisitor! {
    struct Current { frame: Frame }
    impl Domvisitor {
        fn visit(&self, document: Option<&mut Domdocument>) {
            if document.and_then(|doc| doc.focused_node()).as_ref().is_some_and(eligible)
                && let Some(mut message) = process_message_create(Some(&CefString::from(RETAINED))) {
                self.frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            }
        }
    }
}

pub(super) fn released(frame: &Frame) {
    if frame.is_main() == 1 && frame.is_valid() == 1 {
        frame.visit_dom(Some(&mut Current::new(frame.clone())));
    }
}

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

    pub(super) fn accepts_field(&self, field: NonZeroU32, browser: &Browser) -> bool {
        self.web
            && self.tools.is_none()
            && !self.covered()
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
