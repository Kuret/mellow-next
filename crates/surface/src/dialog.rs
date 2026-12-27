//! Page dialogs have no path to a profile, relay or log. A reply is
//! meaningful only to the same live view with the same outstanding ID.
pub use mellow_address::{dialog_message, dialog_origin, dialog_value};
use serde::{Deserialize, Serialize};
use std::{fmt, num::NonZeroU32};

pub type DialogId = NonZeroU32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageDialog {
    pub id: DialogId,
    pub origin: String,
    pub kind: DialogKind,
    pub message: String,
    pub initial: String,
}

impl fmt::Debug for PageDialog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageDialog")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DialogEvent {
    Show(PageDialog),
    Closed(DialogId),
}

impl DialogEvent {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Show(prompt) => prompt.valid(),
            Self::Closed(_) => true,
        }
    }
}

impl PageDialog {
    pub fn valid(&self) -> bool {
        dialog_origin(&self.origin).as_ref() == Some(&self.origin)
            && dialog_message(&self.message)
            && dialog_value(&self.initial)
            && (self.kind == DialogKind::Prompt || self.initial.is_empty())
    }
    pub fn matches(&self, page: &str) -> bool {
        dialog_origin(page).as_ref() == Some(&self.origin)
    }
}

/// None is Cancel. An accepted alert or confirmation has an empty value.
/// An empty prompt reply is distinct from cancelling it.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogReply {
    pub id: DialogId,
    pub value: Option<String>,
}

impl fmt::Debug for DialogReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DialogReply")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl DialogReply {
    pub fn dismiss(id: DialogId) -> Self {
        Self { id, value: None }
    }

    pub fn valid(&self) -> bool {
        self.value.as_deref().is_none_or(dialog_value)
    }

    pub fn applies(&self, id: DialogId, kind: DialogKind) -> bool {
        self.id == id
            && self.valid()
            && (kind == DialogKind::Prompt || self.value.as_ref().is_none_or(String::is_empty))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, Packet, WebEvent};

    #[test]
    fn only_a_canonical_origin_can_label_the_dialog() {
        let mut d = PageDialog {
            id: DialogId::MIN,
            origin: "https://water.example".into(),
            kind: DialogKind::Confirm,
            message: "Remove tag?".into(),
            initial: String::new(),
        };
        assert!(d.valid());
        assert!(d.matches("https://water.example:443/a"));
        assert!(!d.matches("http://water.example"));
        assert!(!d.matches("https://water.example:8443"));
        assert!(!d.matches("https://water.example.spoof.test"));
        d.initial = "private".into();
        assert!(!d.valid());
        d.kind = DialogKind::Prompt;
        let event = WebEvent::Dialog(DialogEvent::Show(d.clone()));
        let mut bytes = Vec::new();
        Packet::Event(event.clone()).write(&mut bytes).unwrap();
        assert!(
            matches!(Packet::read(&mut bytes.as_slice()).unwrap(),Packet::Event(actual) if actual==event)
        );
        assert!(!format!("{event:?}").contains("private"));
        for origin in [
            "https://water.example/",
            "https://water.example:443",
            "https://water.example/a",
            "https://a@water.example",
            "data:text/plain,x",
            "https://water.example?a",
        ] {
            d.origin = origin.into();
            assert!(!WebEvent::Dialog(DialogEvent::Show(d.clone())).valid());
        }
    }

    #[test]
    fn the_explicit_empty_reply_is_not_a_cancellation() {
        let id = DialogId::MIN;
        let mut reply = DialogReply {
            id,
            value: Some(String::new()),
        };
        assert_ne!(reply, DialogReply::dismiss(id));
        assert!(reply.applies(id, DialogKind::Confirm));
        assert!(!reply.applies(DialogId::new(2).unwrap(), DialogKind::Prompt));
        reply.value = Some("private".into());
        assert!(reply.applies(id, DialogKind::Prompt));
        assert!(!reply.applies(id, DialogKind::Confirm));
        let answer = Control::Dialog(reply.clone());
        assert!(!format!("{answer:?}").contains("private"));
        let mut bytes = Vec::new();
        answer.write(&mut bytes).unwrap();
        assert_eq!(Control::read(&mut bytes.as_slice()).unwrap(), answer);
        for bad in ["\r", "a\u{202e}b", &"x".repeat(4097)] {
            reply.value = Some(bad.into());
            let mut out = vec![];
            Control::Dialog(reply.clone()).write(&mut out).unwrap();
            assert!(Control::read(&mut out.as_slice()).is_err());
        }
    }
}
