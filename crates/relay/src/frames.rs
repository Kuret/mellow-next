//! Voluntary frame checks share the live connection, never the journal.
//! They can drop samples. They must not delay log replay or create a queue
//! proportional to the number of tabs, operations or lifetime of a relay.
use mellow_wire::{
    Id, Seq, Stream,
    frames::{LIFETIME, Reply, Request},
};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct Report {
    stream: Stream,
    seq: Seq,
    viewer: Id,
}

pub(super) struct Check {
    run: Id,
    stream: Stream,
    device: Id,
    until: Instant,
    reported: Seq,
    next: Instant,
    sent: Option<Seq>,
    seen: Vec<Id>,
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
            sent: None,
            seen: Vec::new(),
            reports: reports.subscribe(),
        }
    }

    pub fn expire(check: &mut Option<Self>, now: Instant) {
        if check.as_ref().is_some_and(|c| now >= c.until) {
            *check = None;
        }
    }

    // Only the author of the last committed edit on this connection gets
    // reports. Neither a requested sequence nor a reconnect can subscribe
    // to someone else's edit.
    pub fn committed(&mut self, seq: Seq) {
        if self.sent.is_none_or(|last| seq > last) {
            self.sent = Some(seq);
            self.seen.clear();
        }
    }

    fn forward(&mut self, report: Report, now: Instant) -> Option<Reply> {
        if now >= self.until
            || self.stream != report.stream
            || self.device == report.viewer
            || self.sent != Some(report.seq)
            || self.seen.len() >= 32
            || self.seen.contains(&report.viewer)
        {
            return None;
        }
        self.seen.push(report.viewer);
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
}
