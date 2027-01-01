//! Inspect only the control type in the renderer. A child frame can revoke
//! a target but cannot grant itself access.
use cef::*;

pub(crate) const FIELD: &str = "MellowFieldFocused";
pub(crate) const RETAINED: &str = "MellowFieldRetained";
pub(crate) const BLUR: &str = "MellowFieldCleared";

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

pub(crate) const SELECTION: &str = "MellowPageSelection";

// OSR's browser-side callback lacks field information. Resolve the current
// document selection in its renderer, ignoring all editable controls.
wrap_domvisitor! {
    struct Selection { frame: Frame, revision: i32 }
    impl Domvisitor {
        fn visit(&self, document: Option<&mut Domdocument>) {
            let Some(doc) = document else { return };
            if doc.has_selection() == 0 || doc.focused_node().is_some_and(|node|
                node.is_form_control_element() == 1 || node.is_editable() == 1
            ) {
                return;
            }
            let text = CefString::from(&doc.selection_as_text());
            if text.as_slice().is_some_and(|s| s.len() <= mellow_surface::MAX_TEXT)
                && let Some(mut response) = process_message_create(Some(&CefString::from(SELECTION)))
                && let Some(args) = response.argument_list()
                && args.set_int(0, self.revision) == 1
                && args.set_string(1, Some(&text)) == 1
            {
                self.frame.send_process_message(ProcessId::BROWSER, Some(&mut response));
            }
        }
    }
}

pub(super) fn selected(frame: &Frame, revision: i32) {
    if frame.is_valid() == 1 && frame.is_focused() == 1 {
        frame.visit_dom(Some(&mut Selection::new(frame.clone(), revision)));
    }
}
