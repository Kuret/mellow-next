//! A short, opt-in measurement on the ordinary stream. Time is taken only
//! on the author. A viewer can report the revision its sidebar drew, never
//! acknowledge a sync operation or change the durable cursor.
use crate::{Client, Connection, Snapshot};
use mellow_wire::{
    Id, Seq,
    frames::{LIFETIME, Reply, Request},
};
use std::{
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
    // Elapsed from the start of the local write through the return path.
    pub slowest: Option<Duration>,
}

struct Edit {
    op: Id,
    start: Instant,
    seq: Option<Seq>,
    peers: Vec<Id>,
    slowest: Option<Duration>,
}

struct Run {
    id: Id,
    started: Instant,
    wall: SystemTime,
    ready: bool,
    reported: Seq,
    edit: Option<Edit>,
}

#[derive(Default)]
struct State {
    available: bool,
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

    pub fn connected(&self, available: bool) {
        let mut state = self.state.lock().unwrap();
        state.available = available;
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
        if state.run.as_ref().is_some_and(|run| {
            run.started.elapsed() >= LIFETIME || run.wall.elapsed().unwrap_or(LIFETIME) >= LIFETIME
        }) {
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
            started: Instant::now(),
            wall: SystemTime::now(),
            ready: false,
            reported: revision,
            edit: None,
        });
        self.armed.store(true, Ordering::Release);
        self.control.send_replace(Some(Request::Start(id)));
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
                run.edit = Some(Edit {
                    op,
                    start,
                    seq: None,
                    peers: Vec::new(),
                    slowest: None,
                });
            }
        });
    }

    pub fn confirmed(&self, op: Id, seq: Seq) {
        self.observing(|run| {
            if let Some(edit) = &mut run.edit
                && edit.op == op
            {
                edit.seq.get_or_insert(seq);
            }
        });
    }

    pub fn received(&self, reply: Reply, device: Id) {
        self.observing(|current| match reply {
            Reply::Started(id) if current.id == id => current.ready = true,
            Reply::Frame { run, seq, viewer } if run == current.id && viewer != device => {
                if let Some(edit) = &mut current.edit
                    && edit.seq == Some(seq)
                    && edit.peers.len() < 32
                    && !edit.peers.contains(&viewer)
                {
                    edit.peers.push(viewer);
                    edit.slowest = Some(edit.start.elapsed());
                }
            }
            _ => (),
        });
    }

    fn status(&self) -> FrameCheck {
        let mut state = self.state.lock().unwrap();
        self.expire(&mut state);
        match &state.run {
            None if state.available => FrameCheck::Off,
            None => FrameCheck::Unavailable,
            Some(run) if !run.ready => FrameCheck::Starting,
            Some(run) => FrameCheck::Active(run.edit.as_ref().map(|edit| FrameSample {
                revision: edit.seq,
                age: edit.start.elapsed(),
                responses: edit.peers.len(),
                slowest: edit.slowest,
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
    fn old_relays_never_get_a_frame_request() {
        let monitor = Monitor::default();
        let out = monitor.subscribe();
        monitor.connected(false);
        monitor.start(1);
        assert_eq!(monitor.status(), FrameCheck::Unavailable);
        assert!(!out.has_changed().unwrap());
    }

    #[test]
    fn a_suspended_check_expires_even_if_the_monotonic_clock_stood_still() {
        let monitor = Monitor::default();
        monitor.connected(true);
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
