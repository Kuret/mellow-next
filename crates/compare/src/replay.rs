use super::*;
use std::collections::VecDeque;

const LIMIT: usize = 8;
const MAX_WAIT_MS: u64 = 650;
// A press reaches each native view separately. Start this window at
// delivery, even if probing the hover and press took several frames.
const FOCUS_WINDOW_MS: u64 = 200;
const FOCUS_RECHECK_MS: u64 = 16;
const SETTLE_MS: u64 = 240;
const SWIPE_SETTLE_MS: u64 = 680;
const VERIFY_SCROLL_MS: u64 = 180;

/// No general-purpose keystrokes, characters, shortcuts or clipboard actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    Tab,
    BackTab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Motion,
    Press,
    Release,
    Wheel { dx: i16, dy: i16 },
    Navigation(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gesture {
    pub at: Point,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Command {
    Inspect(Probe),
    Deliver(Gesture),
    // Native touches remain with the view that accepted the down event.
    // Send displacement from that pane's own mapped start, never a new hit.
    Slide {
        from: Point,
        to: Point,
        release: bool,
    },
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Instruction {
    pub pane: usize,
    pub command: Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Stopped {
    pub pane: usize,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug)]
struct Queued {
    entered: u64,
    gesture: Gesture,
    // Preserve the movement that first crossed the tap threshold. It must
    // survive coalescing even if the finger immediately reverses course.
    first_move: Option<FirstMove>,
}

#[derive(Clone, Copy, Debug)]
struct FirstMove {
    to: Point,
    // Decide the axis in device pixels before normalizing for each view.
    horizontal: bool,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    entered: u64,
    at: Point,
    purpose: Purpose,
    gesture: Option<Gesture>,
    first_move: Option<Point>,
    // A scroll correction must stay with the original region.
    previous: Option<Target>,
    recheck_scroll: bool,
}

impl Step {
    fn same_scroller(self, current: Target) -> bool {
        let Some(old) = self.previous else {
            return true;
        };
        if old.matches(current).is_ok() {
            return true;
        }
        // A wheel may have reached the scrollable parent. Require the
        // original page, focus and parent, plus actual movement there.
        old.outer.is_some_and(|parent| {
            parent.offset != current.offset
                && Target {
                    node: parent.node,
                    ..old
                }
                .matches(current)
                .is_ok()
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct FocusCheck {
    target: Target,
    due: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
struct Waiting {
    step: Step,
    id: NonZeroU32,
    hits: [Option<Sample>; LIMIT],
    missed_focus: [bool; LIMIT],
    settling: Option<FocusCheck>,
}

impl Waiting {
    fn scroll(&self, count: usize, mut source: Target, entered: u64) -> Step {
        // Only follow a chained scroll when all panes started at the
        // same end of a list with the same parent.
        if let Some(parent) = source.outer
            && !self.hits[..count].iter().flatten().all(|hit| {
                hit.target.offset == source.offset
                    && hit.target.outer.map(|v| v.node) == Some(parent.node)
            })
        {
            source.outer = None;
        }
        let purpose = match self.step.purpose {
            Purpose::ScrollX | Purpose::PanX => Purpose::AlignX,
            _ => Purpose::AlignY,
        };
        Step {
            entered,
            purpose,
            at: self.step.at,
            previous: Some(source),
            gesture: None,
            first_move: None,
            recheck_scroll: true,
        }
    }

    fn answered(&self, pane: usize) -> bool {
        self.hits[pane].is_some() || self.missed_focus[pane]
    }

    fn request(&self, pane: usize, expected: Option<Target>) -> Instruction {
        // Only a follower gets an offset to apply. The old measurement
        // tells the leader which scrolling ancestor to read again.
        let (purpose, expected) = match (self.step.purpose, expected, self.step.previous) {
            (Purpose::AlignX, None, Some(old)) => (Purpose::MeasureX, Some(old)),
            (Purpose::AlignY, None, Some(old)) => (Purpose::MeasureY, Some(old)),
            (purpose, target, _) => (purpose, target),
        };
        Instruction {
            pane,
            command: Command::Inspect(Probe {
                id: self.id,
                at: self.step.at,
                purpose,
                expected,
            }),
        }
    }
}

/// One local user gesture at a time. A renderer may only answer a pending
/// question for its own pane. It never requests input in another engine.
pub struct Replay {
    count: usize,
    leader: usize,
    next: u32,
    stopped: Option<Stopped>,
    mismatch_point: Option<Point>,
    pressed_at: Option<u64>,
    pending: Option<Waiting>,
    queue: VecDeque<Queued>,
    swipe: Option<Step>,
    settle: Option<Step>,
}

impl Replay {
    pub fn new(count: usize, leader: usize) -> Option<Self> {
        if !(2..=LIMIT).contains(&count) || leader >= count {
            return None;
        }
        Some(Self {
            count,
            leader,
            next: 0,
            stopped: None,
            mismatch_point: None,
            pressed_at: None,
            pending: None,
            queue: VecDeque::new(),
            swipe: None,
            settle: None,
        })
    }

    pub fn leader(&self) -> usize {
        self.leader
    }
    /// No gesture, hit test or correction is outstanding. A leader change
    /// here cannot interrupt an in-flight button or a settling scroll.
    pub fn settled(&self) -> bool {
        self.pressed_at.is_none()
            && self.pending.is_none()
            && self.queue.is_empty()
            && self.settle.is_none()
    }
    pub fn stopped(&self) -> Option<Stopped> {
        self.stopped
    }

    /// Where the user acted in the leading viewport. Never guess a
    /// location in a layout where the matching control wasn't found.
    pub fn mismatch_point(&self) -> Option<Point> {
        self.mismatch_point
    }

    fn reject_hit(&mut self, pane: usize, reason: Reason) -> Vec<Instruction> {
        if reason == Reason::Control
            && pane != self.leader
            && let Some(request) = self.pending.as_ref()
            && matches!(
                request.step.purpose,
                Purpose::Hover
                    | Purpose::Press
                    | Purpose::Release
                    | Purpose::Drag
                    | Purpose::ScrollX
                    | Purpose::ScrollY
                    | Purpose::PanX
                    | Purpose::PanY
            )
            && request.hits[self.leader].is_some()
        {
            // Only keep the submitted point. A renderer cannot supply
            // the marker position or label anything in another pane.
            self.mismatch_point = Some(request.step.at);
        }
        self.stop(pane, reason)
    }

    pub fn stop(&mut self, pane: usize, reason: Reason) -> Vec<Instruction> {
        if self.stopped.is_some() {
            return Vec::new();
        }
        self.stopped = Some(Stopped {
            pane: if pane < self.count { pane } else { self.leader },
            reason,
        });
        self.pending = None;
        self.settle = None;
        self.swipe = None;
        self.queue.clear();
        if self.pressed_at.take().is_some() {
            (0..self.count)
                .map(|pane| Instruction {
                    pane,
                    command: Command::Cancel,
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Called on navigation, zoom or resize. A stale hit must never
    /// authorize a click in the replacement document or viewport.
    pub fn invalidate(&mut self, pane: usize, reason: Reason) -> Vec<Instruction> {
        self.mismatch_point = None;
        if self.pressed_at.is_some()
            || self.pending.is_some_and(|p| {
                matches!(p.step.purpose, Purpose::SampleField | Purpose::InsertSample)
                    || p.step.gesture.is_some_and(|g| g.action != Action::Motion)
            })
            || self
                .queue
                .iter()
                .any(|item| item.gesture.action != Action::Motion)
        {
            return self.stop(pane, reason);
        }
        self.pending = None;
        self.queue.clear();
        self.settle = None;
        Vec::new()
    }

    /// A mismatch may be detected by the hover just before a click. Do
    /// not implicitly turn the pending click into an independent action.
    pub fn needs_decision(&self) -> bool {
        self.stopped.is_some_and(|s| s.reason != Reason::Paused)
    }

    pub fn separate(&mut self) {
        self.mismatch_point = None;
        if let Some(stop) = &mut self.stopped {
            stop.reason = Reason::Paused;
        }
    }

    pub fn resume(&mut self, leader: usize) -> bool {
        if self.stopped.is_none() || leader >= self.count {
            return false;
        }
        self.leader = leader;
        self.mismatch_point = None;
        self.stopped = None;
        true
    }

    /// Submit only genuine local inputs from the selected pane. The app
    /// provides a monotonic clock in milliseconds, including time in queue.
    pub fn input(&mut self, now: u64, pane: usize, gesture: Gesture) -> Vec<Instruction> {
        self.enqueue(now, pane, gesture, None)
    }

    /// The view has observed an actual one-finger movement beyond touch slop.
    /// Taps, mouse presses and drags on controls keep their exact hit checks.
    pub fn begin_swipe(
        &mut self,
        now: u64,
        pane: usize,
        at: Point,
        moved: Point,
        horizontal: bool,
    ) -> Vec<Instruction> {
        if pane != self.leader {
            return Vec::new();
        }
        if at == moved {
            return self.stop(pane, Reason::Interrupted);
        }
        self.enqueue(
            now,
            pane,
            Gesture {
                at,
                action: Action::Press,
            },
            Some(FirstMove {
                to: moved,
                horizontal,
            }),
        )
    }

    fn enqueue(
        &mut self,
        now: u64,
        pane: usize,
        gesture: Gesture,
        first_move: Option<FirstMove>,
    ) -> Vec<Instruction> {
        if self.stopped.is_some() || pane != self.leader {
            return Vec::new();
        }
        if let Some(Queued { gesture: last, .. }) = self.queue.back_mut() {
            match (&mut last.action, gesture.action) {
                (Action::Motion, Action::Motion) => {
                    last.at = gesture.at;
                    return self.tick(now);
                }
                (Action::Wheel { dx, dy }, Action::Wheel { dx: x, dy: y })
                    if last.at == gesture.at
                        && dx.signum() == x.signum()
                        && dy.signum() == y.signum() =>
                {
                    *dx = dx.saturating_add(x);
                    *dy = dy.saturating_add(y);
                    return self.tick(now);
                }
                _ => {}
            }
        }
        if self.queue.len() >= 32 {
            return self.stop(pane, Reason::Timeout);
        }
        self.queue.push_back(Queued {
            entered: now,
            gesture,
            first_move,
        });
        self.tick(now)
    }

    /// One explicit action from the comparison UI. Discard a pending
    /// hover, but never let a sample overtake a click or an earlier edit.
    pub fn sample_text(&mut self, now: u64, pane: usize, at: Point) -> Vec<Instruction> {
        if self.stopped.is_some() || pane != self.leader {
            return Vec::new();
        }
        let cancel = self.invalidate(pane, Reason::Interrupted);
        if self.stopped.is_some() {
            return cancel;
        }
        self.inspect(
            Step {
                entered: now,
                at,
                purpose: Purpose::SampleField,
                gesture: None,
                first_move: None,
                previous: None,
                recheck_scroll: false,
            },
            None,
        )
    }

    /// A native swipe can keep scrolling after the finger has lifted.
    /// Sample the final position only after the release was delivered.
    pub fn after_swipe(
        &mut self,
        now: u64,
        pane: usize,
        at: Point,
        horizontal: bool,
    ) -> Vec<Instruction> {
        if self.stopped.is_some()
            || self.leader != pane
            || self.pressed_at.is_some()
            || self.pending.is_some()
            || !self.queue.is_empty()
        {
            return Vec::new();
        }
        self.settle = None;
        self.inspect(
            Step {
                entered: now,
                at,
                purpose: if horizontal {
                    Purpose::AlignX
                } else {
                    Purpose::AlignY
                },
                previous: None,
                gesture: None,
                first_move: None,
                recheck_scroll: true,
            },
            None,
        )
    }

    fn slide(&self, from: Point, to: Point, release: bool) -> impl Iterator<Item = Instruction> {
        (0..self.count).map(move |pane| Instruction {
            pane,
            command: Command::Slide { from, to, release },
        })
    }

    pub fn tick(&mut self, now: u64) -> Vec<Instruction> {
        if self.stopped.is_some() {
            return Vec::new();
        }
        if let Some(wait) = self.pending.as_mut() {
            if now.saturating_sub(wait.step.entered) > MAX_WAIT_MS {
                let pane = if wait.hits[self.leader].is_none() {
                    self.leader
                } else {
                    (0..self.count)
                        .find(|&i| !wait.answered(i))
                        .unwrap_or(self.leader)
                };
                return self.stop(pane, Reason::Timeout);
            }
            if let Some(check) = &mut wait.settling
                && check.due.is_some_and(|at| now >= at)
            {
                check.due = None;
                return vec![wait.request(self.leader, None)];
            }
            return Vec::new();
        }
        let step = if let Some(Queued {
            entered,
            gesture: g,
            first_move,
        }) = self.queue.pop_front()
        {
            if now.saturating_sub(entered) > MAX_WAIT_MS {
                return self.stop(self.leader, Reason::Timeout);
            }
            if let Some(scroll) = self.swipe {
                let release = match g.action {
                    Action::Motion => false,
                    Action::Release => true,
                    _ => return self.stop(self.leader, Reason::Interrupted),
                };
                if release {
                    self.swipe = None;
                    self.pressed_at = None;
                    self.settle = Some(Step {
                        entered: now.saturating_add(SWIPE_SETTLE_MS),
                        ..scroll
                    });
                }
                let mut out: Vec<_> = self.slide(scroll.at, g.at, release).collect();
                out.extend(self.tick(now));
                return out;
            }
            let purpose = match g.action {
                Action::Motion if self.pressed_at.is_some() => Purpose::Drag,
                Action::Motion => Purpose::Hover,
                Action::Press if self.pressed_at.is_none() => match first_move {
                    None => Purpose::Press,
                    Some(movement) if movement.horizontal => Purpose::PanX,
                    Some(_) => Purpose::PanY,
                },
                Action::Release if self.pressed_at.is_some() => Purpose::Release,
                Action::Wheel { dx, dy } if dx.unsigned_abs() > dy.unsigned_abs() => {
                    Purpose::ScrollX
                }
                Action::Wheel { dy, .. } if dy != 0 => Purpose::ScrollY,
                Action::Navigation(_) if self.pressed_at.is_none() => Purpose::Keyboard,
                _ => return self.stop(self.leader, Reason::Interrupted),
            };
            if purpose != Purpose::Hover {
                self.settle = None;
            }
            Step {
                entered,
                at: g.at,
                purpose,
                gesture: Some(g),
                first_move: first_move.map(|movement| movement.to),
                previous: None,
                recheck_scroll: false,
            }
        } else if let Some(step) = self.settle
            && now >= step.entered
        {
            self.settle = None;
            // Do not align a scroll long after the window was hidden.
            if now.saturating_sub(step.entered) > MAX_WAIT_MS {
                return Vec::new();
            }
            Step {
                entered: now,
                ..step
            }
        } else {
            return Vec::new();
        };
        self.inspect(step, None)
    }

    // Hit tests and layout reads share one sequence. Never reuse an id
    // while late replies can still arrive from these renderers.
    fn next_id(&mut self) -> Option<NonZeroU32> {
        self.next = self.next.checked_add(1)?;
        NonZeroU32::new(self.next)
    }

    pub fn viewport(&mut self) -> Option<Probe> {
        Some(Probe {
            id: self.next_id()?,
            purpose: Purpose::Viewport,
            at: Point::default(),
            expected: None,
        })
    }

    fn inspect(&mut self, step: Step, settling: Option<FocusCheck>) -> Vec<Instruction> {
        let Some(next) = self.next_id() else {
            return self.stop(self.leader, Reason::Interrupted);
        };
        let wait = Waiting {
            step,
            id: next,
            hits: [None; LIMIT],
            missed_focus: [false; LIMIT],
            settling,
        };
        self.pending = Some(wait);
        if settling.is_some() {
            return Vec::new();
        }
        vec![wait.request(self.leader, None)]
    }

    // All panes agreed on an empty field. Recheck each pane at its
    // own measured position, with a new ticket, in the same renderer
    // task that applies the fixed sample. Never resend an insertion.
    fn insert_sample(&mut self, checked: Waiting, source: Target) -> Vec<Instruction> {
        let Some(id) = self.next_id() else {
            return self.stop(self.leader, Reason::Interrupted);
        };
        self.pending = Some(Waiting {
            step: Step {
                purpose: Purpose::InsertSample,
                previous: Some(source),
                ..checked.step
            },
            id,
            hits: [None; LIMIT],
            missed_focus: [false; LIMIT],
            settling: None,
        });
        (0..self.count)
            .map(|pane| {
                let hit = checked.hits[pane].unwrap();
                Instruction {
                    pane,
                    command: Command::Inspect(Probe {
                        id,
                        purpose: Purpose::InsertSample,
                        at: hit.at,
                        expected: Some(hit.target),
                    }),
                }
            })
            .collect()
    }

    pub fn answer(&mut self, now: u64, pane: usize, reply: Reply) -> Vec<Instruction> {
        let Some(wait) = self.pending.as_mut() else {
            return Vec::new();
        };
        if pane >= self.count
            || reply.id() != wait.id
            || wait.settling.is_some_and(|check| check.due.is_some())
            || wait.answered(pane)
            || (wait.step.purpose != Purpose::InsertSample
                && pane != self.leader
                && wait.hits[self.leader].is_none())
        {
            return Vec::new();
        }
        if now.saturating_sub(wait.step.entered) > MAX_WAIT_MS {
            return self.stop(pane, Reason::Timeout);
        }
        let sample = match reply.hit() {
            // The browser may have received the press while one compositor
            // still has its focus change queued. Recheck both documents and
            // the exact hit before moving or releasing. Never repeat a press.
            Err(Reason::Focus)
                if self
                    .pressed_at
                    .is_some_and(|at| now.saturating_sub(at) < FOCUS_WINDOW_MS)
                    && pane != self.leader
                    && matches!(wait.step.purpose, Purpose::Drag | Purpose::Release) =>
            {
                // The other panes still own their queries. WebKit accepts
                // only one at a time, and a late refusal must cancel the
                // gesture even when another pane wants to retry.
                wait.missed_focus[pane] = true;
                return self.after_followers(now);
            }
            // The leader may be dragging a slider or another control.
            // Recheck the exact start as a press before sending anything.
            // A follower's mismatch or a sensitive hit must still stop.
            Err(Reason::Control)
                if pane == self.leader
                    && matches!(wait.step.purpose, Purpose::PanX | Purpose::PanY) =>
            {
                let step = Step {
                    purpose: Purpose::Press,
                    ..wait.step
                };
                return self.inspect(step, None);
            }
            Err(why) => return self.reject_hit(pane, why),
            Ok(sample) => sample,
        };
        wait.hits[pane] = Some(sample);
        if wait.step.purpose == Purpose::InsertSample {
            // Insertion runs in parallel. A follower can acknowledge it
            // before the leader. A timeout or refusal ends replay.
            if let Err(why) = wait.step.previous.unwrap().matches(sample.target) {
                return self.stop(pane, why);
            }
            if wait.hits[..self.count].iter().any(Option::is_none) {
                return Vec::new();
            }
            self.pending = None;
            return self.tick(now);
        }
        if pane == self.leader {
            if wait.step.purpose != Purpose::Keyboard && sample.at != wait.step.at {
                return self.stop(pane, Reason::Layout);
            }
            if let Some(FocusCheck { target: old, .. }) = wait.settling
                && (old.page != sample.target.page || old.node != sample.target.node)
            {
                return self.stop(pane, Reason::Control);
            }
            if !wait.step.same_scroller(sample.target) {
                // Content moved under a completed wheel gesture. Never
                // position an unrelated scroller to compensate.
                self.pending = None;
                return self.tick(now);
            }
            return (0..self.count)
                .filter(|i| *i != pane)
                .map(|i| wait.request(i, Some(sample.target)))
                .collect();
        }
        let source = wait.hits[self.leader].unwrap().target;
        if let Err(why) = source.matches(sample.target) {
            return self.reject_hit(pane, why);
        }
        self.after_followers(now)
    }

    fn after_followers(&mut self, now: u64) -> Vec<Instruction> {
        let wait = self.pending.as_ref().unwrap();
        if (0..self.count).any(|i| !wait.answered(i)) {
            return Vec::new();
        }
        let wait = self.pending.take().unwrap();
        let source = wait.hits[self.leader].unwrap().target;
        if let Some(pane) = wait.missed_focus.iter().position(|v| *v) {
            if self
                .pressed_at
                .is_none_or(|at| now.saturating_sub(at) >= FOCUS_WINDOW_MS)
            {
                return self.stop(pane, Reason::Focus);
            }
            let check = FocusCheck {
                target: source,
                due: Some(now.saturating_add(FOCUS_RECHECK_MS)),
            };
            return self.inspect(wait.step, Some(check));
        }
        if wait.step.purpose == Purpose::SampleField {
            return self.insert_sample(wait, source);
        }
        let mut out = Vec::new();
        if let Some(gesture) = wait.step.gesture {
            match wait.step.purpose {
                Purpose::Press | Purpose::PanX | Purpose::PanY => self.pressed_at = Some(now),
                Purpose::Release => self.pressed_at = None,
                Purpose::ScrollX | Purpose::ScrollY => {
                    self.settle =
                        Some(wait.scroll(self.count, source, now.saturating_add(SETTLE_MS)));
                }
                _ => {}
            }
            for (pane, hit) in wait.hits.iter().take(self.count).enumerate() {
                let at = hit.unwrap().at;
                out.push(Instruction {
                    pane,
                    command: Command::Deliver(Gesture { at, ..gesture }),
                });
            }
            if let Some(to) = wait.step.first_move {
                if wait.step.purpose == Purpose::Press {
                    // A control drag still checks each point before dispatch.
                    self.queue.push_front(Queued {
                        entered: wait.step.entered,
                        gesture: Gesture {
                            at: to,
                            action: Action::Motion,
                        },
                        first_move: None,
                    });
                } else {
                    self.swipe = Some(wait.scroll(self.count, source, now));
                    out.extend(self.slide(wait.step.at, to, false));
                }
            }
        } else if wait.step.recheck_scroll {
            // A native animation can finish after the first correction, or
            // coast through it in a follower. Sample the same scroller once
            // more. Never dispatch another wheel or keep chasing page code.
            let outer = wait
                .step
                .previous
                .filter(|old| old.node == source.node && old.offset == source.offset)
                .and_then(|old| old.outer);
            self.settle = Some(Step {
                entered: now.saturating_add(VERIFY_SCROLL_MS),
                previous: Some(Target { outer, ..source }),
                recheck_scroll: false,
                ..wait.step
            });
        }
        out.extend(self.tick(now));
        out
    }
}
