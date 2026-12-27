//! Only one question per live view. A reply is single use and may be
//! invalidated by the renderer before the UI consumes its next batch.
use mellow_surface::{DialogEvent, DialogId, DialogKind, DialogReply};

#[derive(Default)]
pub(super) struct Inbox {
    last: Option<DialogId>,
    waiting: Option<DialogKind>,
}

impl Inbox {
    pub fn record(&mut self, event: &DialogEvent) -> bool {
        match event {
            DialogEvent::Show(d)
                if self.waiting.is_none() && self.last.is_none_or(|last| last < d.id) =>
            {
                self.last = Some(d.id);
                self.waiting = Some(d.kind);
            }
            DialogEvent::Closed(id) if self.last == Some(*id) => self.waiting = None,
            _ => return false,
        }
        true
    }

    pub fn answer(&mut self, reply: &DialogReply) -> bool {
        if let (Some(id), Some(kind)) = (self.last, self.waiting)
            && reply.applies(id, kind)
        {
            self.waiting = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::PageDialog;

    #[test]
    fn replies_belong_to_one_live_question() {
        let first = DialogId::MIN;
        let second = DialogId::new(2).unwrap();
        let show = |id| {
            DialogEvent::Show(PageDialog {
                id,
                kind: DialogKind::Confirm,
                origin: "https://water.example".into(),
                message: "Stay?".into(),
                initial: String::new(),
            })
        };
        let mut inbox = Inbox::default();
        assert!(!inbox.answer(&DialogReply::dismiss(first)));
        assert!(inbox.record(&show(first)));
        assert!(!inbox.record(&show(second)));
        assert!(!inbox.answer(&DialogReply::dismiss(second)));
        assert!(!inbox.answer(&DialogReply {
            id: first,
            value: Some("unexpected".into())
        }));
        assert!(inbox.answer(&DialogReply::dismiss(first)));
        assert!(!inbox.answer(&DialogReply::dismiss(first)));
        assert!(inbox.record(&DialogEvent::Closed(first)));
        assert!(!inbox.record(&show(first)));
        assert!(inbox.record(&show(second)));
        assert!(!inbox.record(&DialogEvent::Closed(first)));
        assert!(inbox.record(&DialogEvent::Closed(second)));
        assert!(!inbox.answer(&DialogReply::dismiss(second)));
    }
}
