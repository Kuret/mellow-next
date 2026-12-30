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
    pending: Option<Seq>,
    broadcast: broadcast::Sender<Report>,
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
            pending: None,
            broadcast: reports.clone(),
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
        let report = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(active.next.into()), if active.pending.is_some() => {
                let seq = active.pending.take()?;
                let now = Instant::now();
                if now < active.until {
                    let report = active.release(seq, now);
                    let _ = active.broadcast.send(report);
                }
                return None;
            }
            report = active.reports.recv() => report.ok()?,
        };
        active.forward(report, Instant::now())
    }

    fn report(&mut self, run: Id, seq: Seq, cursor: Seq, now: Instant) -> Option<Report> {
        if run != self.run || seq <= self.reported || seq > cursor || now >= self.until {
            return None;
        }
        self.reported = seq;
        // The viewer sends each revision once. Keep the final draw in a
        // burst without holding up the WebSocket reader or log replay.
        if now < self.next {
            self.pending = Some(seq);
            return None;
        }
        self.pending = None;
        Some(self.release(seq, now))
    }

    fn release(&mut self, seq: Seq, now: Instant) -> Report {
        self.next = now + Duration::from_millis(32);
        Report {
            stream: self.stream,
            seq,
            viewer: self.device,
        }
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
        assert!(view.report(run, 13, 13, next).is_none());
        assert!(view.report(run, 14, 14, next).is_some());
        assert!(view.pending.is_none());
        assert!(view.report(run, 15, 15, now + LIFETIME).is_none());
        let mut active = Some(view);
        Check::expire(&mut active, now + LIFETIME);
        assert!(active.is_none());
        assert_eq!(bus.receiver_count(), 0);
    }

    #[tokio::test]
    async fn a_burst_delivers_the_final_draw_without_a_second_request() {
        let (bus, mut notices) = broadcast::channel(8);
        let now = Instant::now();
        let run = Id::new_v4();
        let mut view = Check::start(&bus, run, stream(), Id::new_v4(), 11, now);
        assert!(view.report(run, 12, 12, now).is_some());
        assert!(view.report(run, 13, 14, now).is_none());
        assert!(view.report(run, 14, 14, now).is_none());
        assert!(view.report(run, 13, 14, now).is_none());
        assert!(notices.is_empty());
        let mut active = Some(view);
        tokio::time::timeout(Duration::from_secs(2), Check::next(&mut active))
            .await
            .unwrap();
        assert_eq!(notices.try_recv().unwrap().seq, 14);
        assert!(notices.is_empty());
        assert!(active.unwrap().pending.is_none());
    }

    #[test]
    fn replies_stay_on_the_exact_author_revision_even_after_retries() {
        let (bus, _) = broadcast::channel(16);
        let now = Instant::now();
        let run = Id::new_v4();
        let root = stream();
        let mut writer = Check::start(&bus, run, root, Id::new_v4(), 5, now);
        for seq in [6, 9, 12] {
            writer.committed(seq);
        }
        let viewer = Id::new_v4();
        let report = |seq| Report {
            stream: root,
            seq,
            viewer,
        };
        for missing in [5, 7, 8, 10, 11, 13] {
            assert!(writer.forward(report(missing), now).is_none());
        }
        for seq in [12, 6, 9] {
            assert_eq!(
                writer.forward(report(seq), now),
                Some(Reply::Frame { run, seq, viewer })
            );
            writer.committed(seq);
            assert!(writer.forward(report(seq), now).is_none());
        }
    }

    #[test]
    fn retention_is_bounded_per_revision_and_per_check() {
        let (bus, _) = broadcast::channel(16);
        let now = Instant::now();
        let root = stream();
        let mut writer = Check::start(&bus, Id::new_v4(), root, Id::new_v4(), 0, now);
        let reply = |seq| Report {
            stream: root,
            seq,
            viewer: Id::new_v4(),
        };
        for seq in 1..=REVISIONS as Seq + 3 {
            writer.committed(seq);
        }
        for seq in 1..4 {
            writer.committed(seq); // A retry must not evict a newer result.
            assert!(writer.forward(reply(seq), now).is_none());
        }
        assert_eq!(writer.sent.len(), REVISIONS);
        for seq in [4, 5] {
            for _ in 0..VIEWERS {
                assert!(writer.forward(reply(seq), now).is_some());
            }
            assert!(writer.forward(reply(seq), now).is_none());
        }
        assert_eq!(writer.sent[2].seen.capacity(), 0);
        assert!(writer.forward(reply(6), now + LIFETIME).is_none());
    }
}
