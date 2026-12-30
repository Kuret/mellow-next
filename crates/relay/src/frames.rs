//! Voluntary frame checks share the live connection, never the journal.
//! They can drop samples. They must not delay log replay or create a queue
//! proportional to the number of tabs, operations or lifetime of a relay.
use mellow_wire::{
    Id, Seq, Stream,
    frames::{LIFETIME, Reply, Request},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::broadcast;

const REVISIONS: usize = 32;
const VIEWERS: usize = 32;

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug))]
struct Report {
    stream: Stream,
    seq: Seq,
    viewer: Id,
}

// One entry per opt-in connection. Two overlapping connections for the
// same device still count as a single viewer. Nothing goes into the log.
struct Participant {
    stream: Stream,
    device: Id,
    until: Instant,
}

#[derive(Clone)]
pub(super) struct Hub {
    tx: broadcast::Sender<Report>,
    active: Arc<Mutex<Vec<Arc<Participant>>>>,
}

impl Hub {
    pub fn new() -> Self {
        Self {
            tx: broadcast::channel(64).0,
            active: Arc::default(),
        }
    }

    fn viewers(&self, author: &Participant, now: Instant) -> Vec<Id> {
        let mut ids: Vec<_> = self
            .active
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.stream == author.stream && p.device != author.device && now < p.until)
            .map(|p| p.device)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

struct Sent {
    seq: Seq,
    viewers: Viewers,
}

enum Viewers {
    // The original check accepts one report per device. A counted check
    // also excludes devices that joined after this edit.
    Seen(Vec<Id>),
    Waiting(Vec<Id>),
}

impl Viewers {
    fn accept(&mut self, device: Id) -> Option<()> {
        match self {
            Self::Waiting(ids) => {
                let index = ids.iter().position(|id| *id == device)?;
                ids.swap_remove(index);
            }
            Self::Seen(ids) => {
                if ids.len() >= VIEWERS || ids.contains(&device) {
                    return None;
                }
                ids.push(device);
            }
        }
        Some(())
    }
}

pub(super) struct Check {
    run: Id,
    participant: Arc<Participant>,
    counts: bool,
    initial: Seq,
    reported: Seq,
    next: Instant,
    pending: Option<Seq>,
    hub: Hub,
    sent: VecDeque<Sent>,
    reports: broadcast::Receiver<Report>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.hub
            .active
            .lock()
            .unwrap()
            .retain(|other| !Arc::ptr_eq(other, &self.participant));
    }
}

impl Check {
    pub fn start(
        hub: &Hub,
        run: Id,
        stream: Stream,
        device: Id,
        cursor: Seq,
        now: Instant,
    ) -> Self {
        let participant = Arc::new(Participant {
            stream,
            device,
            until: now + LIFETIME,
        });
        hub.active.lock().unwrap().push(participant.clone());
        Self {
            run,
            participant,
            counts: false,
            initial: cursor,
            reported: cursor,
            next: now,
            pending: None,
            hub: hub.clone(),
            sent: VecDeque::new(),
            reports: hub.tx.subscribe(),
        }
    }

    pub fn expire(check: &mut Option<Self>, now: Instant) {
        if check.as_ref().is_some_and(|c| now >= c.participant.until) {
            *check = None;
        }
    }

    // Only the author of recent committed edits on this connection gets
    // reports. Neither a requested sequence nor a reconnect can subscribe
    // to someone else's edit.
    pub fn committed(&mut self, seq: Seq) -> Option<Reply> {
        let now = Instant::now();
        if seq <= self.initial
            || now >= self.participant.until
            || self.sent.back().is_some_and(|last| seq <= last.seq)
        {
            return None;
        }
        if self.sent.len() == REVISIONS {
            self.sent.pop_front();
        }
        let (viewers, notice) = if self.counts {
            let mut ids = self.hub.viewers(&self.participant, now);
            let count = u32::try_from(ids.len()).unwrap_or(u32::MAX);
            // Keep the full denominator even if the check exceeds its reply budget.
            ids.truncate(VIEWERS);
            ids.shrink_to_fit();
            (
                Viewers::Waiting(ids),
                Some(Reply::Viewers {
                    run: self.run,
                    seq,
                    count,
                }),
            )
        } else {
            (Viewers::Seen(Vec::new()), None)
        };
        self.sent.push_back(Sent { seq, viewers });
        notice
    }

    fn forward(&mut self, report: Report, now: Instant) -> Option<Reply> {
        if now >= self.participant.until
            || self.participant.stream != report.stream
            || self.participant.device == report.viewer
        {
            return None;
        }
        let entry = self
            .sent
            .iter_mut()
            .rev()
            .find(|entry| entry.seq == report.seq)?;
        entry.viewers.accept(report.viewer)?;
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
                if now < active.participant.until {
                    let report = active.release(seq, now);
                    let _ = active.hub.tx.send(report);
                }
                return None;
            }
            report = active.reports.recv() => report.ok()?,
        };
        active.forward(report, Instant::now())
    }

    fn report(&mut self, run: Id, seq: Seq, cursor: Seq, now: Instant) -> Option<Report> {
        if run != self.run || seq <= self.reported || seq > cursor || now >= self.participant.until
        {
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
            stream: self.participant.stream,
            seq,
            viewer: self.participant.device,
        }
    }
}

pub(super) fn receive(
    active: &mut Option<Check>,
    hub: &Hub,
    request: Request,
    stream: Stream,
    device: Id,
    cursor: Seq,
) -> Option<Reply> {
    let now = Instant::now();
    match request {
        Request::Start(run) | Request::StartCounted(run) => {
            let mut check = Check::start(hub, run, stream, device, cursor, now);
            check.counts = matches!(request, Request::StartCounted(_));
            *active = Some(check);
            Some(Reply::Started(run))
        }
        Request::Stop => {
            *active = None;
            None
        }
        Request::Frame { run, seq } => {
            let frame = active.as_mut()?.report(run, seq, cursor, now)?;
            let _ = hub.tx.send(frame);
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
        let bus = Hub::new();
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
        bus.tx.send(report).unwrap();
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
            bus.tx.send(bad).unwrap();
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
        bus.tx.send(report).unwrap();
        assert_eq!(Check::next(&mut writer).await, None);
        receive(&mut writer, &bus, Request::Stop, root, source, 6);
        assert!(writer.is_none());
    }

    #[test]
    fn rejects_old_or_unsent_revisions_and_limits_bursts() {
        let bus = Hub::new();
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
        assert_eq!(bus.tx.receiver_count(), 0);
    }

    #[tokio::test]
    async fn a_burst_delivers_the_final_draw_without_a_second_request() {
        let bus = Hub::new();
        let mut notices = bus.tx.subscribe();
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
    fn stop_restart_and_expire_drop_a_pending_final_draw() {
        let bus = Hub::new();
        let notices = bus.tx.subscribe();
        let now = Instant::now();
        let root = stream();
        let device = Id::new_v4();
        let burst = |run| {
            let mut view = Check::start(&bus, run, root, device, 11, now);
            let first = view.report(run, 12, 12, now).unwrap();
            assert_eq!(first.seq, 12);
            assert!(view.report(run, 13, 13, now).is_none());
            assert_eq!(view.pending, Some(13));
            view
        };

        let run = Id::new_v4();
        let mut active = Some(burst(run));
        Check::expire(&mut active, now);
        assert_eq!(active.as_ref().and_then(|check| check.pending), Some(13));
        Check::expire(&mut active, now + LIFETIME);
        assert!(active.is_none());
        assert!(notices.is_empty());

        let mut active = Some(burst(run));
        receive(&mut active, &bus, Request::Stop, root, device, 13);
        assert!(active.is_none());
        assert!(notices.is_empty());

        let mut active = Some(burst(run));
        let restarted = Id::new_v4();
        assert_eq!(
            receive(
                &mut active,
                &bus,
                Request::Start(restarted),
                root,
                device,
                13
            ),
            Some(Reply::Started(restarted))
        );
        let check = active.as_ref().unwrap();
        assert_eq!(check.run, restarted);
        assert!(check.pending.is_none());
        assert!(notices.is_empty());
    }

    #[test]
    fn replies_stay_on_the_exact_author_revision_even_after_retries() {
        let bus = Hub::new();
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
        let bus = Hub::new();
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
        assert!(matches!(&writer.sent[2].viewers,Viewers::Seen(ids) if ids.capacity() == 0));
        assert!(writer.forward(reply(6), now + LIFETIME).is_none());
    }
    #[test]
    fn counted_checks_freeze_the_other_active_devices_at_each_commit() {
        let hub = Hub::new();
        let now = Instant::now();
        let root = stream();
        let run = Id::new_v4();
        let me = Id::new_v4();
        let a = Id::new_v4();
        let b = Id::new_v4();
        let mut writer = None;
        assert_eq!(
            receive(&mut writer, &hub, Request::StartCounted(run), root, me, 9),
            Some(Reply::Started(run))
        );
        let mut writer = writer.unwrap();
        let start = |stream, device, at| Check::start(&hub, Id::new_v4(), stream, device, 0, at);
        let same_device = start(root, me, now);
        let other_stream = start(stream(), b, now);
        let expired = start(root, b, now - LIFETIME);
        let first = start(root, a, now);
        let reconnect = start(root, a, now);
        let count = |seq, count| Some(Reply::Viewers { run, seq, count });
        assert!(writer.committed(9).is_none());
        assert_eq!(writer.committed(10), count(10, 1));
        drop(first);
        let next = start(root, b, now);
        assert!(writer.committed(10).is_none());
        assert_eq!(writer.committed(11), count(11, 2));
        let reply = |viewer, seq| Report {
            stream: root,
            seq,
            viewer,
        };
        assert!(writer.forward(reply(b, 10), now).is_none());
        assert!(writer.forward(reply(a, 10), now).is_some());
        assert!(writer.forward(reply(a, 10), now).is_none());
        drop((next, reconnect));
        assert_eq!(writer.committed(12), count(12, 0));
        assert!(writer.forward(reply(b, 11), now).is_some());
        drop((same_device, other_stream, expired, writer));
        assert!(hub.active.lock().unwrap().is_empty());
    }
}
