//! A short, opt-in measurement on the ordinary stream. Time is taken only
//! on the author. A viewer can report the revision its sidebar drew, never
//! acknowledge a sync operation or change the durable cursor.
use crate::{Client, Connection, Snapshot};
use mellow_wire::{
    Id, Seq,
    frames::{LIFETIME, Reply, Request},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameCheck {
    Unavailable,
    Off,
    Starting,
    Active(Option<FrameSample>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSample {
    pub revision: Option<Seq>,
    pub age: Duration,
    pub responses: usize,
    /// Number of other devices checking at commit. Older relays omit it.
    pub expected: Option<u32>,
    // Elapsed from the start of the local write through the return path.
    pub slowest: Option<Duration>,
}

const HISTORY: usize = 32;

/// A snapshot from one opt-in check. Neither the device nor the operation
/// identifiers leave the monitor in the exported history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameHistory {
    pub total: usize,
    pub edits: Vec<FrameReading>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameReading {
    pub revision: Option<Seq>,
    pub expected: Option<u32>,
    /// Viewer numbers are assigned in order of appearance in this report.
    pub replies: Vec<(usize, Duration)>,
}

struct Edit {
    op: Id,
    start: Instant,
    seq: Option<Seq>,
    expected: Option<u32>,
    replies: Vec<(Id, Duration)>,
}

struct Run {
    id: Id,
    counted: bool,
    started: Instant,
    wall: SystemTime,
    ready: bool,
    reported: Seq,
    total: usize,
    edits: VecDeque<Edit>,
}

impl Run {
    fn remaining(&self) -> Duration {
        let age = self
            .started
            .elapsed()
            .max(self.wall.elapsed().unwrap_or(LIFETIME));
        LIFETIME.saturating_sub(age)
    }
}

#[derive(Default)]
struct State {
    available: bool,
    counts: bool,
    run: Option<Run>,
}

pub(crate) struct Monitor {
    armed: AtomicBool,
    state: Mutex<State>,
    control: watch::Sender<Option<Request>>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            armed: AtomicBool::new(false),
            state: Mutex::default(),
            control: watch::channel(None).0,
        }
    }
}

impl Monitor {
    pub fn subscribe(&self) -> watch::Receiver<Option<Request>> {
        self.control.subscribe()
    }

    pub fn connected(&self, frames: Option<u16>, counts: Option<u16>) {
        let mut state = self.state.lock().unwrap();
        state.available = frames == Some(mellow_wire::frames::VERSION);
        state.counts = counts == Some(mellow_wire::frames::COUNTS);
        state.run = None;
        self.armed.store(false, Ordering::Release);
    }

    pub fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        if state.run.take().is_some() {
            self.armed.store(false, Ordering::Release);
            self.control.send_replace(Some(Request::Stop));
        }
    }

    fn expire(&self, state: &mut State) {
        if state
            .run
            .as_ref()
            .is_some_and(|run| run.remaining().is_zero())
        {
            state.run = None;
            self.armed.store(false, Ordering::Release);
            self.control.send_replace(Some(Request::Stop));
        }
    }

    fn start(&self, revision: Seq) {
        let mut state = self.state.lock().unwrap();
        self.expire(&mut state);
        if !state.available || state.run.is_some() {
            return;
        }
        let id = Id::new_v4();
        state.run = Some(Run {
            id,
            counted: state.counts,
            started: Instant::now(),
            wall: SystemTime::now(),
            ready: false,
            reported: revision,
            total: 0,
            edits: VecDeque::new(),
        });
        self.armed.store(true, Ordering::Release);
        self.control.send_replace(Some(if state.counts {
            Request::StartCounted(id)
        } else {
            Request::Start(id)
        }));
    }

    fn observing<T>(&self, work: impl FnOnce(&mut Run) -> T) -> Option<T> {
        if !self.armed.load(Ordering::Acquire) {
            return None;
        }
        let mut state = self.state.lock().unwrap();
        self.expire(&mut state);
        state.run.as_mut().map(work)
    }

    pub fn start_write(&self) -> Option<(Id, Instant)> {
        self.observing(|run| run.ready.then(|| (run.id, Instant::now())))
            .flatten()
    }

    pub fn written(&self, id: Id, start: Instant, op: Id) {
        self.observing(|run| {
            if run.id == id {
                if run.edits.len() == HISTORY {
                    run.edits.pop_front();
                }
                run.total = run.total.saturating_add(1);
                run.edits.push_back(Edit {
                    op,
                    start,
                    seq: None,
                    expected: None,
                    replies: Vec::new(),
                });
            }
        });
    }

    pub fn confirmed(&self, op: Id, seq: Seq) {
        self.observing(|run| {
            if let Some(edit) = run.edits.iter_mut().rev().find(|edit| edit.op == op) {
                edit.seq.get_or_insert(seq);
            }
        });
    }

    pub fn received(&self, reply: Reply, device: Id) {
        self.observing(|current| match reply {
            Reply::Started(id) if current.id == id => current.ready = true,
            Reply::Viewers { run, seq, count } if current.counted && run == current.id => {
                if let Some(edit) = current
                    .edits
                    .iter_mut()
                    .rev()
                    .find(|edit| edit.seq == Some(seq))
                    && edit.replies.len() <= count as usize
                {
                    edit.expected.get_or_insert(count);
                }
            }
            Reply::Frame { run, seq, viewer } if run == current.id && viewer != device => {
                // A reply in flight for an earlier revision must not be
                // attributed to the latest local write.
                if let Some(edit) = current
                    .edits
                    .iter_mut()
                    .rev()
                    .find(|edit| edit.seq == Some(seq))
                    && edit.replies.len() < 32
                    && edit
                        .expected
                        .is_none_or(|n| edit.replies.len() < n as usize)
                    && !edit.replies.iter().any(|(id, _)| *id == viewer)
                {
                    edit.replies.push((viewer, edit.start.elapsed()));
                }
            }
            _ => (),
        });
    }

    fn history(&self) -> Option<FrameHistory> {
        self.observing(|run| {
            if !run.ready || run.edits.is_empty() {
                return None;
            }
            let mut numbers = BTreeMap::new();
            let edits = run
                .edits
                .iter()
                .map(|edit| {
                    let replies = edit
                        .replies
                        .iter()
                        .map(|&(id, elapsed)| {
                            let next = numbers.len() + 1;
                            (*numbers.entry(id).or_insert(next), elapsed)
                        })
                        .collect();
                    FrameReading {
                        revision: edit.seq,
                        expected: edit.expected,
                        replies,
                    }
                })
                .collect();
            Some(FrameHistory {
                total: run.total,
                edits,
            })
        })
        .flatten()
    }

    fn status(&self) -> FrameCheck {
        let mut state = self.state.lock().unwrap();
        self.expire(&mut state);
        match &state.run {
            None if state.available => FrameCheck::Off,
            None => FrameCheck::Unavailable,
            Some(run) if !run.ready => FrameCheck::Starting,
            Some(run) => FrameCheck::Active(run.edits.back().map(|edit| FrameSample {
                revision: edit.seq,
                age: edit.start.elapsed(),
                responses: edit.replies.len(),
                expected: edit.expected,
                slowest: edit.replies.last().map(|(_, time)| *time),
            })),
        }
    }
}

fn current(view: &Snapshot) -> bool {
    view.connection == Connection::Connected
        && view.model.is_some()
        && !view.replaying
        && view.held.is_none()
}

impl Client {
    pub fn frame_check(&self) -> FrameCheck {
        if self.shared.parent.is_some() || !current(&self.snapshot()) {
            return FrameCheck::Unavailable;
        }
        self.shared.frames.status()
    }

    pub fn frame_time_left(&self) -> Option<Duration> {
        self.shared.frames.observing(|run| run.remaining())
    }

    pub fn frame_history(&self) -> Option<FrameHistory> {
        if self.shared.parent.is_some() || !current(&self.snapshot()) {
            return None;
        }
        self.shared.frames.history()
    }

    pub fn enable_frame_check(&self, enabled: bool) {
        let view = self.shared.view.borrow();
        if enabled && self.shared.parent.is_none() && current(&view) {
            self.shared.frames.start(view.applied);
        } else {
            self.shared.frames.stop();
        }
    }

    // Only the latest applied, stable sidebar may send a frame report.
    // The ticket also distinguishes a delayed callback from an earlier run.
    pub fn frame_ticket(&self, revision: Seq) -> Option<Id> {
        let view = self.shared.view.borrow();
        self.shared
            .frames
            .observing(|run| {
                (run.ready
                    && current(&view)
                    && view.pending == 0
                    && view.applied == revision
                    && revision > run.reported)
                    .then_some(run.id)
            })
            .flatten()
    }

    pub fn sidebar_frame(&self, ticket: Id, revision: Seq) {
        let view = self.shared.view.borrow();
        self.shared.frames.observing(|run| {
            if run.ready
                && current(&view)
                && view.pending == 0
                && view.applied == revision
                && revision > run.reported
                && run.id == ticket
            {
                run.reported = revision;
                self.shared
                    .frames
                    .control
                    .send_replace(Some(Request::Frame {
                        run: run.id,
                        seq: revision,
                    }));
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_bind_to_the_exact_edit_and_expire_with_the_check() {
        let monitor = Monitor::default();
        monitor.connected(Some(mellow_wire::frames::VERSION), None);
        monitor.start(1);
        let run = monitor.state.lock().unwrap().run.as_ref().unwrap().id;
        let device = Id::new_v4();
        let other = Id::new_v4();
        let late = Id::new_v4();
        monitor.received(Reply::Started(run), device);
        assert!(monitor.history().is_none());
        let one = Id::new_v4();
        let two = Id::new_v4();
        monitor.written(run, Instant::now(), one);
        monitor.written(run, Instant::now(), two);
        monitor.confirmed(one, 2);
        monitor.confirmed(two, 4);
        let reply = |run, seq, viewer| monitor.received(Reply::Frame { run, seq, viewer }, device);
        reply(run, 2, other);
        reply(run, 2, other);
        reply(run, 2, device);
        reply(Id::new_v4(), 4, late);
        reply(run, 3, late);
        assert!(matches!(
            monitor.status(),
            FrameCheck::Active(Some(FrameSample {
                responses: 0,
                revision: Some(4),
                ..
            }))
        ));
        reply(run, 4, late);
        reply(run, 4, other);
        let history = monitor.history().unwrap();
        assert_eq!(history.total, 2);
        assert_eq!(history.edits.len(), 2);
        let viewers = |i: usize| {
            history.edits[i]
                .replies
                .iter()
                .map(|&(n, _)| n)
                .collect::<Vec<_>>()
        };
        assert_eq!(viewers(0), [1]);
        assert_eq!(viewers(1), [2, 1]);
        for id in [one, two, device, run, late, other] {
            assert!(!format!("{history:?}").contains(&id.to_string()));
        }
        monitor.state.lock().unwrap().run.as_mut().unwrap().wall = SystemTime::now() - LIFETIME;
        assert!(monitor.history().is_none());
    }

    #[test]
    fn a_long_burst_keeps_only_the_last_local_writes() {
        let monitor = Monitor::default();
        monitor.connected(Some(mellow_wire::frames::VERSION), None);
        monitor.start(1);
        let run = monitor.state.lock().unwrap().run.as_ref().unwrap().id;
        let device = Id::new_v4();
        monitor.received(Reply::Started(run), device);
        for n in 1..=HISTORY * 3 {
            let op = Id::new_v4();
            monitor.written(run, Instant::now(), op);
            monitor.confirmed(op, n as Seq);
        }
        monitor.received(
            Reply::Frame {
                run,
                seq: 1,
                viewer: Id::new_v4(),
            },
            device,
        );
        let history = monitor.history().unwrap();
        assert_eq!(history.total, HISTORY * 3);
        assert_eq!(history.edits.len(), HISTORY);
        assert_eq!(history.edits[0].revision, Some((HISTORY * 2 + 1) as Seq));
        assert!(history.edits.iter().all(|edit| edit.replies.is_empty()));
        monitor.stop();
        assert!(monitor.history().is_none());
        monitor.start(1);
        assert!(monitor.history().is_none());
    }

    #[test]
    fn only_a_negotiated_count_can_fill_the_expected_viewers_for_an_edit() {
        use mellow_wire::frames::{COUNTS, VERSION};
        let monitor = Monitor::default();
        let device = Id::new_v4();
        let op = Id::new_v4();
        for version in [None, Some(COUNTS + 1), Some(COUNTS)] {
            monitor.connected(Some(VERSION), version);
            monitor.start(1);
            let request = monitor.subscribe().borrow().clone().unwrap();
            let run = match request {
                Request::Start(id) if version != Some(COUNTS) => id,
                Request::StartCounted(id) if version == Some(COUNTS) => id,
                _ => panic!("unexpected timing request"),
            };
            monitor.received(Reply::Started(run), device);
            monitor.written(run, Instant::now(), op);
            monitor.confirmed(op, 2);
            let count =
                |run, seq, count| monitor.received(Reply::Viewers { run, seq, count }, device);
            count(Id::new_v4(), 2, 5);
            count(run, 3, 5);
            count(run, 2, 2);
            count(run, 2, 3);
            let expected = (version == Some(COUNTS)).then_some(2);
            assert_eq!(monitor.history().unwrap().edits[0].expected, expected);
            for _ in 0..3 {
                monitor.received(
                    Reply::Frame {
                        run,
                        seq: 2,
                        viewer: Id::new_v4(),
                    },
                    device,
                );
            }
            assert_eq!(
                monitor.history().unwrap().edits[0].replies.len(),
                expected.unwrap_or(3) as usize
            );
        }
    }

    #[test]
    fn old_relays_never_get_a_frame_request() {
        let monitor = Monitor::default();
        let out = monitor.subscribe();
        monitor.connected(None, None);
        monitor.start(1);
        assert_eq!(monitor.status(), FrameCheck::Unavailable);
        assert!(!out.has_changed().unwrap());
    }

    #[test]
    fn a_suspended_check_expires_even_if_the_monotonic_clock_stood_still() {
        let monitor = Monitor::default();
        monitor.connected(Some(mellow_wire::frames::VERSION), None);
        monitor.start(1);
        let mut out = monitor.subscribe();
        let Some(Request::Start(id)) = *out.borrow_and_update() else {
            panic!()
        };
        monitor.received(Reply::Started(id), Id::new_v4());
        assert_eq!(monitor.status(), FrameCheck::Active(None));
        monitor.state.lock().unwrap().run.as_mut().unwrap().wall = SystemTime::now() - LIFETIME;
        assert!(monitor.start_write().is_none());
        assert_eq!(monitor.status(), FrameCheck::Off);
        assert_eq!(*out.borrow_and_update(), Some(Request::Stop));
    }
}
