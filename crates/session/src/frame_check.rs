//! A UI can report a revision only after drawing its visible marker. The
//! relay never treats this optional timing signal as protocol progress.
use crate::Session;
use mellow_sync::{FrameCheck, FrameHistory, FrameSample};
use std::{fmt::Write as _, time::Duration};

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SidebarCheck {
    pub active: bool,
    pub has_readings: bool,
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

fn elapsed_ms(time: Duration) -> u128 {
    time.as_nanos().div_ceil(1_000_000).max(1)
}

fn report(history: FrameHistory) -> String {
    let complete = |expected: Option<u32>, count: usize| {
        count > 0 && expected.is_some_and(|n| n as usize == count)
    };
    let received = history
        .edits
        .iter()
        .filter(|e| complete(e.expected, e.replies.len()))
        .count();
    let mut text = format!(
        "Mellow Next {} · Sidebar timing\nLocal edits listed\t{} of {}\nEdits with all replies\t{received} of {}\nExpected counts the other devices in the check at each edit. Slowest includes the return trip and needs every expected reply. Viewer numbers apply only to this report.\nRevision\tReplies\tSlowest (ms)\tTimes by viewer (ms)\tExpected\tMissing\n",
        crate::build_label(),
        history.edits.len(),
        history.total,
        history.edits.len()
    );
    for edit in history.edits {
        let revision = edit
            .revision
            .map_or_else(|| "Unconfirmed".into(), |seq| seq.to_string());
        let count = edit.replies.len();
        write!(text, "{revision}\t{count}\t").unwrap();
        if let Some((_, slowest)) = edit.replies.last()
            && complete(edit.expected, count)
        {
            write!(text, "{}\t", elapsed_ms(*slowest)).unwrap();
        } else {
            text.push_str("—\t");
        }
        if count == 0 {
            text.push('—');
        }
        for (i, (number, elapsed)) in edit.replies.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            write!(text, "V{number} {}", elapsed_ms(*elapsed)).unwrap();
        }
        if let Some(n) = edit.expected {
            writeln!(text, "\t{n}\t{}", (n as usize).saturating_sub(count)).unwrap();
        } else {
            text.push_str("\t—\t—\n");
        }
    }
    text
}

fn reading(sample: FrameSample) -> String {
    let Some(seq) = sample.revision else {
        return "Waiting for the relay…".into();
    };
    let count = sample.responses;
    if let Some(expected) = sample.expected {
        if expected == 0 {
            return format!("Revision {seq} · No other devices in the check");
        }
        let mut line = format!("Revision {seq} · {count} of {expected} replied");
        if let Some(time) = sample.slowest
            && count == expected as usize
        {
            write!(line, " · Slowest {} ms", elapsed_ms(time)).unwrap();
        }
        return line;
    }
    // A previous relay version cannot tell us whether the set is complete.
    let Some(time) = sample.slowest else {
        return if sample.age.as_secs() > 0 {
            format!("Revision {seq} · No replies yet")
        } else {
            format!("Revision {seq} · Waiting for replies…")
        };
    };
    let suffix = if count == 1 { "reply" } else { "replies" };
    format!(
        "Revision {seq} · {count} {suffix} · Up to {} ms",
        elapsed_ms(time)
    )
}

#[uniffi::export]
impl Session {
    pub fn sidebar_check(&self) -> Option<SidebarCheck> {
        if !self.paired || self.is_isolated() {
            return None;
        }
        let check = self.client.frame_check();
        let result = match check {
            FrameCheck::Unavailable => return None,
            FrameCheck::Off => return Some(SidebarCheck {
                active: false,
                has_readings: false,
                action: "Start 2-minute check".into(),
                detail: "Start on each device. Keep the Sync check row and the same tab visible. Rename a tab, then check the replies here.".into(),
                result: String::new(),
            }),
            FrameCheck::Starting => "Starting…".into(),
            FrameCheck::Active(None) => "Ready to check the next edit".into(),
            FrameCheck::Active(Some(sample)) => reading(sample),
        };
        let left = self.client.frame_time_left()?.as_millis().div_ceil(1000);
        Some(SidebarCheck {
            active: true,
            has_readings: matches!(check, FrameCheck::Active(Some(_))),
            action: "Stop check".into(),
            detail: format!(
                "{}:{:02} left · A reply means the sidebar drew the revision number. Times include the return trip.",
                left / 60,
                left % 60
            ),
            result,
        })
    }

    pub fn sidebar_report(&self) -> Option<String> {
        if !self.paired || self.is_isolated() {
            return None;
        }
        self.client.frame_history().map(report)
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
    fn copied_readings_include_misses_and_round_up_fractional_milliseconds() {
        use super::{Duration, FrameHistory};
        use mellow_sync::FrameReading;
        let text = super::report(FrameHistory {
            total: 36,
            edits: vec![
                FrameReading {
                    expected: Some(2),
                    revision: Some(5),
                    replies: vec![(2, Duration::ZERO), (1, Duration::from_micros(999_001))],
                },
                FrameReading {
                    expected: Some(4),
                    revision: Some(9),
                    replies: vec![],
                },
                FrameReading {
                    expected: Some(4),
                    revision: Some(11),
                    replies: vec![(1, Duration::from_millis(32))],
                },
                FrameReading {
                    expected: Some(0),
                    revision: Some(13),
                    replies: vec![],
                },
                FrameReading {
                    expected: None,
                    revision: None,
                    replies: vec![],
                },
            ],
        });
        assert!(text.contains("5 of 36"));
        assert!(text.contains("Edits with all replies\t1 of 5"));
        assert!(text.contains("5\t2\t1000\tV2 1, V1 1000\t2\t0\n"));
        assert!(text.contains("9\t0\t—\t—\t4\t4\n"));
        assert!(text.contains("11\t1\t—\tV1 32\t4\t3\n"));
        assert!(text.contains("13\t0\t—\t—\t0\t0\n"));
        assert!(text.ends_with("Unconfirmed\t0\t—\t—\t—\t—\n"));
    }

    #[test]
    fn only_a_complete_set_of_replies_shows_the_slowest_time() {
        let sample = super::FrameSample {
            revision: Some(42),
            age: super::Duration::from_secs(2),
            responses: 1,
            slowest: Some(super::Duration::from_millis(105)),
            expected: Some(4),
        };
        assert_eq!(super::reading(sample), "Revision 42 · 1 of 4 replied");
        let done = super::FrameSample {
            responses: 4,
            ..sample
        };
        assert_eq!(
            super::reading(done),
            "Revision 42 · 4 of 4 replied · Slowest 105 ms"
        );
        let legacy = super::FrameSample {
            expected: None,
            ..sample
        };
        assert_eq!(
            super::reading(legacy),
            "Revision 42 · 1 reply · Up to 105 ms"
        );
    }

    #[test]
    fn only_a_visible_confirmed_revision_can_complete_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let (_rt, _task, a, b) = peers::paired(dir.path());
        for peer in [&a, &b] {
            assert!(!peer.sidebar_check().unwrap().active);
            assert!(peer.sidebar_report().is_none());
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
        assert!(!a.sidebar_check().unwrap().result.contains("1 of 1 replied"));
        b.sidebar_drawn(mark.revision, mark.ticket.unwrap());
        peers::wait_for("sidebar frame", || {
            a.sidebar_check().unwrap().result.contains("1 of 1 replied")
        });
        assert!(b.sidebar_mark(1).unwrap().ticket.is_none());
        assert_eq!(a.sidebar().sequence, 1);
        assert_eq!(b.sidebar().sequence, 1);
        assert!(a.sidebar_check().unwrap().has_readings);
        assert!(b.sidebar_report().is_none());
        let text = a.sidebar_report().unwrap();
        assert!(text.contains("\n1\t1\t"));
        assert!(!text.contains("Work"));
        assert!(!text.contains("http"));
        a.set_sidebar_check(false);
        assert!(a.sidebar_report().is_none());
        assert!(!a.sidebar_check().unwrap().active);
        assert!(a.sidebar_mark(1).is_none());
        b.lock().unwrap();
        b.set_sidebar_check(true);
        assert!(b.sidebar_check().is_none());
        assert!(b.sidebar_mark(1).is_none());
    }
}
