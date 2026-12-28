use super::*;
use mellow_host::PageSemantics;
use std::sync::atomic::{AtomicU32, Ordering};

// A replacement renderer can reuse both the tab ID and its first DOM IDs.
// A fresh serial also gives GPUI a new subtree root for that exact view.
static NEXT_VIEW: AtomicU32 = AtomicU32::new(1);

#[derive(Default)]
pub(super) struct Reader {
    serial: u32,
    active: bool,
    content: Option<Arc<PageSemantics>>,
}

impl Reader {
    fn request(&mut self, enable: bool) -> Option<WebAction> {
        if self.active == enable {
            return None;
        }
        self.active = enable;
        self.content = None;
        if enable {
            self.serial = NEXT_VIEW.fetch_add(1, Ordering::Relaxed);
            while self.serial == 0 {
                self.serial = NEXT_VIEW.fetch_add(1, Ordering::Relaxed);
            }
            Some(WebAction::Accessibility(self.serial))
        } else {
            Some(WebAction::Accessibility(0))
        }
    }

    pub(super) fn receive(&mut self, tree: PageSemantics) {
        if self.active && tree.generation == self.serial {
            self.content = Some(Arc::new(tree));
        }
    }
}

impl Page {
    /// An inactive window or a covered document immediately releases
    /// the local copy. Don't wait for the renderer to acknowledge a lock.
    pub fn read_page(&mut self, enabled: bool) {
        let eligible = enabled
            && self.visible
            && self.host.is_some()
            && self.panel == BlockerPanel::Closed
            && !self.tools_focused()
            && self.attachment.is_none()
            && self.question.is_none()
            && self.failure.is_none()
            && self.stalled().is_none();
        if let Some(request) = self.reader.request(eligible)
            && let Some(host) = &self.host
        {
            host.web(request);
        }
    }

    pub fn semantics(&self) -> Option<&PageSemantics> {
        self.reader.content.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_host::{PageNode, PageRole};

    #[test]
    fn closing_a_space_forgets_page_text_before_any_engine_reply() {
        let mut reader = Reader::default();
        let reply = |generation| PageSemantics {
            generation,
            nodes: vec![PageNode {
                id: 8,
                role: PageRole::Heading,
                label: "Aurora".into(),
                flags: 0,
                level: 2,
            }],
            truncated: false,
        };
        reader.receive(reply(1));
        assert!(reader.content.is_none());
        let Some(WebAction::Accessibility(old)) = reader.request(true) else {
            panic!()
        };
        assert_ne!(old, 0);
        assert_eq!(reader.request(true), None);
        reader.receive(reply(old));
        assert!(reader.content.is_some());
        assert_eq!(reader.request(false), Some(WebAction::Accessibility(0)));
        assert!(reader.content.is_none());
        reader.receive(reply(old));
        assert!(reader.content.is_none());
        let Some(WebAction::Accessibility(new)) = reader.request(true) else {
            panic!()
        };
        assert_ne!(old, new);
        let mut replacement = Reader::default();
        replacement.request(true);
        assert_ne!(replacement.serial, new);
        reader.receive(reply(old));
        assert!(reader.content.is_none());
        reader.receive(reply(new));
        assert!(reader.content.is_some());
    }
}
