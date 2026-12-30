//! A UI can report a revision only after drawing its visible marker. The
//! relay never treats this optional timing signal as protocol progress.
use crate::Session;
use mellow_sync::{FrameCheck, FrameSample};

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SidebarCheck {
    pub active: bool,
    pub action: String,
    pub detail: String,
    pub result: String,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SidebarMark {
    pub label: String,
    pub revision: u64,
    pub ticket: Option<String>,
}

fn reading(sample: FrameSample) -> String {
    let Some(seq) = sample.revision else {
        return "Waiting for the relay…".into();
    };
    let Some(time) = sample.slowest else {
        return if sample.age.as_secs() > 0 {
            format!("Revision {seq} · No replies yet")
        } else {
            format!("Revision {seq} · Waiting for replies…")
        };
    };
    let count = sample.responses;
    let devices = if count == 1 {
        "1 reply".into()
    } else {
        format!("{count} replies")
    };
    let ms = time.as_millis().max(1);
    format!("Revision {seq} · {devices} · Slowest {ms} ms")
}

#[uniffi::export]
impl Session {
    pub fn sidebar_check(&self) -> Option<SidebarCheck> {
        if !self.paired || self.is_isolated() {
            return None;
        }
        let result = match self.client.frame_check() {
            FrameCheck::Unavailable => return None,
            FrameCheck::Off => return Some(SidebarCheck {
                active: false,
                action: "Start 2-minute check".into(),
                detail: "Start on each device. For two minutes, each device in this check reports when its open sidebar has drawn the new revision.".into(),
                result: String::new(),
            }),
            FrameCheck::Starting => "Starting…".into(),
            FrameCheck::Active(None) => "Ready to check the next edit".into(),
            FrameCheck::Active(Some(sample)) => reading(sample),
        };
        Some(SidebarCheck {
            active: true,
            action: "Stop check".into(),
            detail: "Keep the sync check visible in each sidebar. Rename a tab, then check the result here. Times include the return trip. Only devices that reply are counted.".into(),
            result,
        })
    }

    pub fn set_sidebar_check(&self, enabled: bool) {
        if self.paired && !self.is_isolated() {
            self.client.enable_frame_check(enabled);
        }
    }

    pub fn sidebar_mark(&self, revision: u64) -> Option<SidebarMark> {
        if !self.paired
            || self.is_isolated()
            || !matches!(self.client.frame_check(), FrameCheck::Active(_))
        {
            return None;
        }
        Some(SidebarMark {
            label: format!("Sync check · {revision}"),
            revision,
            ticket: self
                .client
                .frame_ticket(revision)
                .map(|ticket| ticket.to_string()),
        })
    }

    pub fn sidebar_drawn(&self, revision: u64, ticket: String) {
        if self.paired
            && !self.is_isolated()
            && let Ok(id) = ticket.parse()
        {
            self.client.sidebar_frame(id, revision);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Action, peers};

    #[test]
    fn only_a_visible_confirmed_revision_can_complete_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let (_rt, _task, a, b) = peers::paired(dir.path());
        for peer in [&a, &b] {
            assert!(!peer.sidebar_check().unwrap().active);
            assert!(peer.sidebar_mark(0).is_none());
            peer.set_sidebar_check(true);
            peers::wait_for("frame check", || peer.sidebar_mark(0).is_some());
        }
        a.perform(Action::NewTab, String::new(), "Work".into())
            .unwrap();
        peers::wait_for("new revision", || {
            b.sidebar().sequence == 1 && a.sidebar().pending == 0
        });
        let mark = b.sidebar_mark(1).unwrap();
        assert_eq!(mark.label, "Sync check · 1");
        assert!(b.sidebar_mark(0).unwrap().ticket.is_none());
        assert!(!a.sidebar_check().unwrap().result.contains("1 reply"));
        b.sidebar_drawn(mark.revision, mark.ticket.unwrap());
        peers::wait_for("sidebar frame", || {
            a.sidebar_check().unwrap().result.contains("1 reply")
        });
        assert!(b.sidebar_mark(1).unwrap().ticket.is_none());
        assert_eq!(a.sidebar().sequence, 1);
        assert_eq!(b.sidebar().sequence, 1);
        a.set_sidebar_check(false);
        assert!(!a.sidebar_check().unwrap().active);
        assert!(a.sidebar_mark(1).is_none());
        b.lock().unwrap();
        b.set_sidebar_check(true);
        assert!(b.sidebar_check().is_none());
        assert!(b.sidebar_mark(1).is_none());
    }
}
