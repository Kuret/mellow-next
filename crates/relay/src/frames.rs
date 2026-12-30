//! Voluntary frame checks share the live connection, never the journal.
//! They can drop samples. They must not delay log replay or create a queue
//! proportional to the number of tabs, operations or lifetime of a relay.
use mellow_wire::{
    Id, Seq, Stream,
    frames::{LIFETIME, Reply, Request},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

const REVISIONS: usize = 32;
const VIEWERS: usize = 32;

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct Report {
    stream: Stream,
    seq: Seq,
    viewer: Id,
}

struct Sent {
    seq: Seq,
    seen: Vec<Id>,
}

pub(super) struct Check {
    run: Id,
    stream: Stream,
    device: Id,
    until: Instant,
    reported: Seq,
    next: Instant,
    sent: VecDeque<Sent>,
    reports: broadcast::Receiver<Report>,
}

impl Check {
    pub fn start(
        reports: &broadcast::Sender<Report>,
        run: Id,
        stream: Stream,
        device: Id,
        cursor: Seq,
        now: Instant,
    ) -> Self {
        Self {
            run,
            stream,
            device,
            until: now + LIFETIME,
            reported: cursor,
            next: now,
            sent: VecDeque::new(),
            reports: reports.subscribe(),
        }
    }

    pub fn expire(check: &mut Option<Self>, now: Instant) {
        if check.as_ref().is_some_and(|c| now >= c.until) {
            *check = None;
        }
    }

    // Only the author of recent committed edits on this connection gets
    // reports. Neither a requested sequence nor a reconnect can subscribe
    // to someone else's edit.
    pub fn committed(&mut self, seq: Seq) {
        if self.sent.back().is_some_and(|last| seq <= last.seq) {
            return;
        }
        if self.sent.len() == REVISIONS {
            self.sent.pop_front();
        }
        self.sent.push_back(Sent {
            seq,
            seen: Vec::new(),
        });
    }

    fn forward(&mut self, report: Report, now: Instant) -> Option<Reply> {
        if now >= self.until || self.stream != report.stream || self.device == report.viewer {
            return None;
        }
        let entry = self
            .sent
            .iter_mut()
            .rev()
            .find(|entry| entry.seq == report.seq)?;
        if entry.seen.len() >= VIEWERS || entry.seen.contains(&report.viewer) {
            return None;
        }
        entry.seen.push(report.viewer);
        Some(Reply::Frame {
            run: self.run,
            seq: report.seq,
            viewer: report.viewer,
        })
    }

    pub async fn next(check: &mut Option<Self>) -> Option<Reply> {
        let Some(active) = check else {
            return std::future::pending().await;
        };
        let report = active.reports.recv().await.ok()?;
        active.forward(report, Instant::now())
    }

    fn report(&mut self, run: Id, seq: Seq, cursor: Seq, now: Instant) -> Option<Report> {
        if run != self.run
            || seq <= self.reported
            || seq > cursor
            || now >= self.until
            || now < self.next
        {
            return None;
        }
        self.reported = seq;
        self.next = now + Duration::from_millis(32);
        Some(Report {
            stream: self.stream,
            seq,
            viewer: self.device,
        })
    }
}

pub(super) fn receive(
    active: &mut Option<Check>,
    reports: &broadcast::Sender<Report>,
    request: Request,
    stream: Stream,
    device: Id,
    cursor: Seq,
) -> Option<Reply> {
    let now = Instant::now();
    match request {
        Request::Start(run) => {
            *active = Some(Check::start(reports, run, stream, device, cursor, now));
            Some(Reply::Started(run))
        }
        Request::Stop => {
            *active = None;
            None
        }
        Request::Frame { run, seq } => {
            let frame = active.as_mut()?.report(run, seq, cursor, now)?;
            let _ = reports.send(frame);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stream() -> Stream {
        Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        }
    }

    #[tokio::test]
    async fn reports_only_reach_the_active_author_once_per_viewer() {
        let (bus, _) = broadcast::channel(8);
        let source = Id::new_v4();
        let other = Id::new_v4();
        let root = stream();
        let run = Id::new_v4();
        let mut writer = None;
        let mut reader = None;
        assert_eq!(
            receive(&mut writer, &bus, Request::Start(run), root, source, 5),
            Some(Reply::Started(run))
        );
        let reader_run = Id::new_v4();
        receive(
            &mut reader,
            &bus,
            Request::Start(reader_run),
            root,
            other,
            5,
        );
        let report = Report {
            stream: root,
            seq: 6,
            viewer: other,
        };
        bus.send(report).unwrap();
        assert_eq!(Check::next(&mut writer).await, None); // no local write
        writer.as_mut().unwrap().committed(6);
        for bad in [
            Report {
                stream: stream(),
                ..report
            },
            Report {
                stream: Stream {
                    epoch: Id::new_v4(),
                    ..root
                },
                ..report
            },
            Report {
                viewer: source,
                ..report
            },
            Report { seq: 5, ..report },
        ] {
            bus.send(bad).unwrap();
            assert_eq!(Check::next(&mut writer).await, None);
        }
        receive(
            &mut reader,
            &bus,
            Request::Frame {
                run: reader_run,
                seq: 6,
            },
            root,
            other,
            6,
        );
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: 6,
                viewer: other
            })
        );
        bus.send(report).unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        receive(&mut writer, &bus, Request::Stop, root, source, 6);
        assert!(writer.is_none());
    }

    #[test]
    fn rejects_old_or_unsent_revisions_and_limits_bursts() {
        let (bus, _) = broadcast::channel(8);
        let now = Instant::now();
        let run = Id::new_v4();
        let mut view = Check::start(&bus, run, stream(), Id::new_v4(), 11, now);
        assert!(view.report(run, 11, 12, now).is_none());
        assert!(view.report(run, 13, 12, now).is_none());
        assert!(view.report(Id::new_v4(), 12, 12, now).is_none());
        assert!(view.report(run, 12, 12, now).is_some());
        assert!(view.report(run, 13, 13, now).is_none());
        let next = now + Duration::from_millis(100);
        assert!(view.report(run, 12, 13, next).is_none());
        assert!(view.report(run, 13, 13, next).is_some());
        assert!(view.report(run, 14, 14, now + LIFETIME).is_none());
        let mut active = Some(view);
        Check::expire(&mut active, now + LIFETIME);
        assert!(active.is_none());
        assert_eq!(bus.receiver_count(), 0);
    }

    #[tokio::test]
    async fn forwards_delayed_and_out_of_order_reports_for_sparse_revisions() {
        let (bus, _) = broadcast::channel(16);
        let author = Id::new_v4();
        let fast = Id::new_v4();
        let slow = Id::new_v4();
        let root = stream();
        let run = Id::new_v4();
        let fast_run = Id::new_v4();
        let slow_run = Id::new_v4();
        let mut writer = None;
        let mut fast_viewer = None;
        let mut slow_viewer = None;
        assert_eq!(
            receive(&mut writer, &bus, Request::Start(run), root, author, 5),
            Some(Reply::Started(run))
        );
        receive(
            &mut fast_viewer,
            &bus,
            Request::Start(fast_run),
            root,
            fast,
            5,
        );
        receive(
            &mut slow_viewer,
            &bus,
            Request::Start(slow_run),
            root,
            slow,
            5,
        );
        for seq in [6, 9, 12] {
            writer.as_mut().unwrap().committed(seq);
        }
        // Missing or non-author revisions never receive credit.
        for missing in [5, 7, 8, 10, 11, 13] {
            bus.send(Report {
                stream: root,
                seq: missing,
                viewer: fast,
            })
            .unwrap();
            assert_eq!(Check::next(&mut writer).await, None);
        }
        // A later revision arriving first does not discard or credit earlier ones.
        receive(
            &mut fast_viewer,
            &bus,
            Request::Frame {
                run: fast_run,
                seq: 12,
            },
            root,
            fast,
            12,
        );
        receive(
            &mut slow_viewer,
            &bus,
            Request::Frame {
                run: slow_run,
                seq: 6,
            },
            root,
            slow,
            12,
        );
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: 12,
                viewer: fast,
            })
        );
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: 6,
                viewer: slow,
            })
        );
        // Out-of-order delayed reply for middle revision still reaches the author.
        bus.send(Report {
            stream: root,
            seq: 9,
            viewer: fast,
        })
        .unwrap();
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: 9,
                viewer: fast,
            })
        );
        // Repeat report from the same viewer for an earlier revision is deduplicated.
        bus.send(Report {
            stream: root,
            seq: 6,
            viewer: slow,
        })
        .unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        receive(&mut writer, &bus, Request::Stop, root, author, 12);
        receive(&mut fast_viewer, &bus, Request::Stop, root, fast, 12);
        receive(&mut slow_viewer, &bus, Request::Stop, root, slow, 12);
        assert!(writer.is_none());
        assert_eq!(bus.receiver_count(), 0);
    }

    #[tokio::test]
    async fn bounds_retained_revisions_and_viewers_per_revision() {
        let (bus, _) = broadcast::channel(16);
        let author = Id::new_v4();
        let root = stream();
        let run = Id::new_v4();
        let now = Instant::now();
        let mut writer = Some(Check::start(&bus, run, root, author, 0, now));
        for seq in 1..=(REVISIONS as Seq + 3) {
            writer.as_mut().unwrap().committed(seq);
        }
        {
            let active = writer.as_ref().unwrap();
            assert_eq!(active.sent.len(), REVISIONS);
            assert!(active.sent.iter().all(|entry| entry.seen.capacity() == 0));
        }
        // Evicted revisions are rejected.
        for evicted in [1, 2, 3] {
            bus.send(Report {
                stream: root,
                seq: evicted,
                viewer: Id::new_v4(),
            })
            .unwrap();
            assert_eq!(Check::next(&mut writer).await, None);
        }
        // Per-revision viewer dedup is capped at VIEWERS and allocated on demand.
        let oldest = 4;
        let newest = REVISIONS as Seq + 3;
        for _ in 0..VIEWERS {
            let viewer = Id::new_v4();
            bus.send(Report {
                stream: root,
                seq: oldest,
                viewer,
            })
            .unwrap();
            assert_eq!(
                Check::next(&mut writer).await,
                Some(Reply::Frame {
                    run,
                    seq: oldest,
                    viewer,
                })
            );
        }
        bus.send(Report {
            stream: root,
            seq: oldest,
            viewer: Id::new_v4(),
        })
        .unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        // Untouched revisions still allocate nothing; other revisions keep their own cap.
        assert_eq!(writer.as_ref().unwrap().sent[1].seen.capacity(), 0);
        for _ in 0..VIEWERS {
            let viewer = Id::new_v4();
            bus.send(Report {
                stream: root,
                seq: newest,
                viewer,
            })
            .unwrap();
            assert_eq!(
                Check::next(&mut writer).await,
                Some(Reply::Frame {
                    run,
                    seq: newest,
                    viewer,
                })
            );
        }
        bus.send(Report {
            stream: root,
            seq: newest,
            viewer: Id::new_v4(),
        })
        .unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        // Expired check rejects even a retained revision and drops all state on expire.
        assert!(
            writer
                .as_mut()
                .unwrap()
                .forward(
                    Report {
                        stream: root,
                        seq: 5,
                        viewer: Id::new_v4(),
                    },
                    now + LIFETIME,
                )
                .is_none()
        );
        Check::expire(&mut writer, now + LIFETIME);
        assert!(writer.is_none());
        assert_eq!(bus.receiver_count(), 0);
    }

    #[tokio::test]
    async fn duplicate_receipts_keep_dedup_state_and_window() {
        let (bus, _) = broadcast::channel(16);
        let author = Id::new_v4();
        let first_viewer = Id::new_v4();
        let second_viewer = Id::new_v4();
        let root = stream();
        let run = Id::new_v4();
        let mut writer = None;
        receive(&mut writer, &bus, Request::Start(run), root, author, 5);
        writer.as_mut().unwrap().committed(6);
        writer.as_mut().unwrap().committed(9);
        bus.send(Report {
            stream: root,
            seq: 6,
            viewer: first_viewer,
        })
        .unwrap();
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: 6,
                viewer: first_viewer,
            })
        );
        // Duplicate receipts for tracked revisions must not clear seen viewers.
        writer.as_mut().unwrap().committed(6);
        writer.as_mut().unwrap().committed(9);
        bus.send(Report {
            stream: root,
            seq: 6,
            viewer: first_viewer,
        })
        .unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        bus.send(Report {
            stream: root,
            seq: 6,
            viewer: second_viewer,
        })
        .unwrap();
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: 6,
                viewer: second_viewer,
            })
        );
        // Duplicate receipt for an already-evicted revision must not re-admit it or evict newer edits.
        for seq in 10..=(10 + REVISIONS as Seq) {
            writer.as_mut().unwrap().committed(seq);
        }
        let oldest_retained = 11;
        writer.as_mut().unwrap().committed(6);
        bus.send(Report {
            stream: root,
            seq: 6,
            viewer: Id::new_v4(),
        })
        .unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        bus.send(Report {
            stream: root,
            seq: oldest_retained,
            viewer: first_viewer,
        })
        .unwrap();
        assert_eq!(
            Check::next(&mut writer).await,
            Some(Reply::Frame {
                run,
                seq: oldest_retained,
                viewer: first_viewer,
            })
        );
    }
}
