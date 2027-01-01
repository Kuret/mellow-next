//! One pane leads. It always gets the input the user gives it. Every other
//! pane looks for the same control on its own page and follows at its own
//! pace. A pane that can't follow one action stays in the group and tries
//! again with the next one. Nothing here waits for the slowest engine.
use super::*;
use std::collections::VecDeque;
use std::sync::Arc;

const LIMIT: usize = 8;
/// The leading page names a control before it gets the click. A page that
/// is too busy to answer couldn't handle the click any sooner. Past this
/// point the click goes to the leader alone.
const LEADER_MS: u64 = 2000;
const FOLLOWER_MS: u64 = 2500;
/// An action can wait for a follower that is still loading.
const PAGE_MS: u64 = 8000;
const RETRY_MS: u64 = 220;
const FIELD_MS: u64 = 2500;
const CLICK_MS: u64 = 5000;
/// A cookie dialog can open seconds later in one engine than in another.
const CONSENT_MS: u64 = 15_000;
const SETTLE_MS: u64 = 240;
const SWIPE_SETTLE_MS: u64 = 680;
const VERIFY_SCROLL_MS: u64 = 180;
const CHOICE_MS: u64 = 200;
/// A hand moves a little during a click. A drag goes further.
const SLACK: u16 = 500;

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

/// A keystroke or text the app holds. Only its number travels here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Typed {
    pub ticket: u32,
    /// Enter can submit the form around a field.
    pub submits: bool,
    /// Enter and Space can press the focused control.
    pub presses: bool,
    pub down: bool,
    /// An unfinished composition belongs to the leading pane alone.
    pub local: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Motion,
    Press,
    Release,
    Wheel { dx: i16, dy: i16 },
    Navigation(Key),
    Typed(Typed),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gesture {
    pub at: Point,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Instruction {
    pub pane: usize,
    pub command: Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Stopped {
    pub pane: usize,
    pub reason: Reason,
}

/// What the app knows about the page in a pane. The numbers only need to
/// be equal for equal addresses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub origin: u64,
    pub address: u64,
    /// Shows a current frame and can take input.
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Linked,
    /// Still looking for the control, or waiting for its page.
    Waiting,
    /// Missed an action. It rejoins with the next one that matches.
    Diverged(Reason),
}

/// The way to a control, through the frames around it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    hops: Vec<Hop>,
    sample: Sample,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Hop {
    frame: FrameRef,
    area: Area,
    target: Target,
}

impl Found {
    fn at(&self) -> Point {
        self.hops
            .iter()
            .rev()
            .fold(self.sample.at, |at, hop| hop.area.point(at))
    }

    fn area(&self) -> Area {
        self.hops
            .iter()
            .rev()
            .fold(self.sample.area, |area, hop| hop.area.outward(area))
    }

    fn root(&self, depth: usize) -> Self {
        let mut target = Target {
            origin: self
                .hops
                .get(depth)
                .map_or(self.sample.target.origin, |hop| hop.target.origin),
            within: Point { x: 32768, y: 32768 },
            ..Target::default()
        };
        target.keys[0] = fingerprint("viewport");
        Self {
            hops: self.hops[..depth].to_vec(),
            sample: Sample {
                at: target.within,
                area: Area::WHOLE,
                target,
            },
        }
    }
}

// The same checksum as in target.js, for a name both sides know.
fn fingerprint(name: &str) -> [u32; 2] {
    name.bytes().fold([2_166_136_261, 5381], |[a, b], c| {
        [
            (a ^ u32::from(c)).wrapping_mul(16_777_619),
            b.wrapping_mul(33) ^ u32::from(c),
        ]
    })
}

/// A question to one pane, asked again in each frame on the way down.
#[derive(Clone, Debug)]
struct Ask {
    id: NonZeroU32,
    since: u64,
    purpose: Purpose,
    hops: Vec<Hop>,
}

#[derive(Clone, Debug)]
enum Task {
    Point(Gesture),
    Pan {
        at: Point,
        to: Point,
        horizontal: bool,
    },
    Measure {
        found: Arc<Found>,
        horizontal: bool,
        only: Option<usize>,
    },
    Choice(Arc<Found>),
    Sample(Point),
}

#[derive(Clone, Debug)]
enum Job {
    Hover(Arc<Found>),
    Press(Press),
    Drag(Point),
    Release(Point),
    Wheel {
        found: Arc<Found>,
        dx: i16,
        dy: i16,
    },
    Type {
        found: Arc<Found>,
        gesture: Gesture,
    },
    Align {
        found: Arc<Found>,
        horizontal: bool,
    },
    Choose(Arc<Found>),
    Pan {
        from: Point,
        found: Arc<Found>,
        horizontal: bool,
        to: Point,
        release: bool,
    },
    Sample(Arc<Found>),
}

impl Job {
    /// Movement is only worth following while it happens.
    fn lasting(&self) -> bool {
        matches!(
            self,
            Self::Press(_) | Self::Type { .. } | Self::Choose(_) | Self::Release(_)
        )
    }

    fn goal(&self) -> Option<(&Arc<Found>, Purpose)> {
        let axis = |horizontal: &bool, x, y| if *horizontal { x } else { y };
        Some(match self {
            Self::Hover(found) => (found, Purpose::Hover),
            Self::Press(press) => (&press.found, Purpose::Press),
            Self::Wheel { found, dx, dy } => {
                (found, wheel_purpose(*dx, *dy).unwrap_or(Purpose::ScrollY))
            }
            Self::Type { found, .. } => (found, Purpose::Keyboard),
            Self::Align { found, horizontal } => {
                (found, axis(horizontal, Purpose::AlignX, Purpose::AlignY))
            }
            Self::Choose(found) => (found, Purpose::Choose),
            Self::Pan {
                found, horizontal, ..
            } => (found, axis(horizontal, Purpose::PanX, Purpose::PanY)),
            Self::Sample(found) => (found, Purpose::SampleField),
            Self::Drag(_) | Self::Release(_) => return None,
        })
    }
}

fn wheel_purpose(dx: i16, dy: i16) -> Option<Purpose> {
    if dx.unsigned_abs() > dy.unsigned_abs() {
        Some(Purpose::ScrollX)
    } else {
        (dy != 0).then_some(Purpose::ScrollY)
    }
}

#[derive(Clone, Debug)]
struct Press {
    found: Arc<Found>,
    number: u32,
    /// The button came up before this pane found the control.
    clicked: bool,
    until: u64,
    next: u64,
    tries: u32,
}

#[derive(Clone, Debug)]
struct Work {
    entered: u64,
    next: u64,
    /// Where the leader was when the user acted.
    page: Place,
    job: Job,
}

/// The control a pane holds down, and where the leader holds its own.
#[derive(Clone, Copy, Debug)]
struct Grip {
    area: Area,
    source: Area,
    /// Already in the state the click leads to, so nothing was sent.
    idle: bool,
    touch: bool,
}

impl Grip {
    /// Where the finger went down in the leading pane. Only the distance from
    /// there counts, so a swipe can run past the edge of a smaller pane.
    fn start(&self) -> Point {
        let [x, y, ..] = self.source.0;
        Point {
            x: x as u16,
            y: y as u16,
        }
    }
}

#[derive(Debug, Default)]
struct Lane {
    place: Place,
    queue: VecDeque<Work>,
    asking: Option<(Ask, Work)>,
    grip: Option<Grip>,
    owed: Vec<(Place, Press)>,
    wheel: Option<Point>,
    lost_field: bool,
    /// This pane got the last key that went down.
    typing: bool,
    missed: Option<Reason>,
}

impl Lane {
    fn clear(&mut self) {
        *self = Self {
            place: self.place,
            ..Self::default()
        };
    }

    fn idle(&self) -> bool {
        self.queue.is_empty() && self.asking.is_none() && self.owed.is_empty()
    }
}

#[derive(Clone, Debug)]
struct Held {
    number: u32,
    at: Point,
    area: Area,
    moved: bool,
    touch: bool,
    /// A list or a sign-in form. The other panes sit this one out.
    local: bool,
}

#[derive(Clone, Debug)]
struct Scroll {
    found: Arc<Found>,
    at: Point,
    horizontal: bool,
    due: u64,
    again: bool,
}

#[derive(Clone, Debug)]
struct Choosing {
    found: Arc<Found>,
    open: bool,
    due: u64,
    until: u64,
}

pub struct Replay {
    count: usize,
    leader: usize,
    next: u32,
    presses: u32,
    stopped: Option<Stopped>,
    asking: Option<(Ask, Task)>,
    queue: VecDeque<(u64, Task)>,
    hover: Option<Point>,
    held: Option<Held>,
    scroll: Option<Scroll>,
    choosing: Option<Choosing>,
    lanes: Vec<Lane>,
    mark: Option<(u32, Point)>,
    kept: Option<Reason>,
    /// Where the last key went down, until the next question.
    key: Option<Arc<Found>>,
    sampled: bool,
}

type Out = Vec<Instruction>;

impl Replay {
    pub fn new(count: usize, leader: usize) -> Option<Self> {
        if !(2..=LIMIT).contains(&count) || leader >= count {
            return None;
        }
        Some(Self {
            count,
            leader,
            next: 0,
            presses: 0,
            stopped: None,
            asking: None,
            queue: VecDeque::new(),
            hover: None,
            held: None,
            scroll: None,
            choosing: None,
            lanes: (0..count)
                .map(|_| Lane {
                    place: Place {
                        ready: true,
                        ..Place::default()
                    },
                    ..Lane::default()
                })
                .collect(),
            mark: None,
            kept: None,
            key: None,
            sampled: false,
        })
    }

    pub fn leader(&self) -> usize {
        self.leader
    }

    /// No gesture, search or correction is outstanding.
    pub fn settled(&self) -> bool {
        self.held.is_none()
            && self.asking.is_none()
            && self.queue.is_empty()
            && self.hover.is_none()
            && self.scroll.is_none()
            && self.lanes.iter().all(Lane::idle)
    }

    /// The leading pane is still busy with something the user did there.
    pub fn leading(&self) -> bool {
        self.held.is_some() || self.asking.is_some() || !self.queue.is_empty()
    }

    pub fn stopped(&self) -> Option<Stopped> {
        self.stopped
    }

    pub fn link(&self, pane: usize) -> Link {
        let Some(lane) = self.lanes.get(pane).filter(|_| pane != self.leader) else {
            return Link::Linked;
        };
        if let Some(reason) = lane.missed {
            Link::Diverged(reason)
        } else if !lane.owed.is_empty()
            || lane.queue.iter().any(|work| work.job.lasting())
            || matches!(&lane.asking, Some((_, Work { job: Job::Press(press), .. })) if press.tries > 0)
        {
            Link::Waiting
        } else {
            Link::Linked
        }
    }

    /// Where the user acted in the leading viewport, while another pane
    /// still misses that click. Never guess a location in its layout.
    pub fn mismatch_point(&self) -> Option<Point> {
        let (number, at) = self.mark?;
        self.lanes
            .iter()
            .enumerate()
            .any(|(i, lane)| {
                i != self.leader
                    && (lane.missed.is_some()
                        || !lane.owed.is_empty()
                        || matches!(&lane.asking, Some((_, Work { job: Job::Press(press), .. }))
                            if press.number == number && press.tries > 0))
            })
            .then_some(at)
    }

    /// The last key or click stayed in the leading pane, because the field
    /// or form is private.
    pub fn kept_private(&self) -> bool {
        self.kept == Some(Reason::Sensitive)
    }

    pub fn place(&mut self, pane: usize, place: Place) {
        if let Some(lane) = self.lanes.get_mut(pane) {
            lane.place = place;
        }
    }

    pub fn stop(&mut self, pane: usize, reason: Reason) -> Out {
        if self.stopped.is_some() {
            return Vec::new();
        }
        self.stopped = Some(Stopped {
            pane: if pane < self.count { pane } else { self.leader },
            reason,
        });
        let mut out = Vec::new();
        for (pane, lane) in self.lanes.iter_mut().enumerate() {
            let held = if pane == self.leader {
                self.held.is_some()
            } else {
                lane.grip.is_some_and(|grip| !grip.idle)
            };
            if held {
                out.push(Instruction {
                    pane,
                    command: Command::Cancel,
                });
            }
            lane.clear();
        }
        self.reset();
        out
    }

    fn reset(&mut self) {
        self.asking = None;
        self.queue.clear();
        self.hover = None;
        self.held = None;
        self.scroll = None;
        self.choosing = None;
        self.mark = None;
        self.kept = None;
        self.key = None;
        self.sampled = false;
    }

    /// Call when a pane shows a new document, or when its layout changes.
    /// A stale hit must never authorize a click in the replacement.
    pub fn invalidate(&mut self, pane: usize, reason: Reason) -> Out {
        if self.stopped.is_some() || pane >= self.count {
            return Vec::new();
        }
        if pane != self.leader {
            let lane = &mut self.lanes[pane];
            if let Some((_, work)) = lane.asking.take()
                && work.job.lasting()
            {
                lane.queue.push_front(work);
            }
            lane.queue.retain(|work| work.job.lasting());
            lane.wheel = None;
            lane.lost_field = false;
            lane.typing = false;
            if reason == Reason::Page {
                lane.grip = None;
                lane.missed = None;
                lane.owed
                    .retain(|(_, press)| press.found.sample.target.is(Target::CONSENT));
            }
            return Vec::new();
        }
        self.mark = None;
        self.hover = None;
        self.scroll = None;
        self.key = None;
        let mut out = Vec::new();
        let pending = self
            .asking
            .take()
            .map(|(ask, task)| (ask.since, task))
            .into_iter()
            .chain(std::mem::take(&mut self.queue))
            .collect::<Vec<_>>();
        for (_, task) in pending {
            // Text keeps its order on the next page. A click doesn't mean
            // the same thing there.
            if let Task::Point(
                gesture @ Gesture {
                    action: Action::Typed(_) | Action::Navigation(_),
                    ..
                },
            ) = task
            {
                out.push(self.deliver(self.leader, gesture));
            }
        }
        if reason == Reason::Page {
            self.choosing = None;
            self.kept = None;
        }
        if reason == Reason::Layout && self.held.take().is_some() {
            out.push(Instruction {
                pane: self.leader,
                command: Command::Cancel,
            });
            for pane in self.followers() {
                out.extend(self.let_go(pane));
            }
        }
        out
    }

    fn let_go(&mut self, pane: usize) -> Option<Instruction> {
        let grip = self.lanes[pane].grip.take()?;
        (!grip.idle).then_some(Instruction {
            pane,
            command: Command::Cancel,
        })
    }

    pub fn needs_decision(&self) -> bool {
        self.stopped.is_some_and(|s| s.reason != Reason::Paused)
    }

    pub fn separate(&mut self) {
        self.mark = None;
        if let Some(stop) = &mut self.stopped {
            stop.reason = Reason::Paused;
        }
    }

    pub fn resume(&mut self, leader: usize) -> bool {
        if self.stopped.is_none() || leader >= self.count {
            return false;
        }
        self.leader = leader;
        self.stopped = None;
        self.reset();
        for lane in &mut self.lanes {
            lane.clear();
        }
        true
    }

    fn followers(&self) -> impl Iterator<Item = usize> + use<> {
        let leader = self.leader;
        (0..self.count).filter(move |&pane| pane != leader)
    }

    fn deliver(&self, pane: usize, gesture: Gesture) -> Instruction {
        Instruction {
            pane,
            command: Command::Deliver(gesture),
        }
    }

    /// Submit only genuine local inputs from the selected pane. The app
    /// provides a monotonic clock in milliseconds.
    pub fn input(&mut self, now: u64, pane: usize, gesture: Gesture) -> Out {
        if self.stopped.is_some() || pane != self.leader {
            return Vec::new();
        }
        let mut out = Vec::new();
        if gesture.action == Action::Motion && self.held.is_none() && !self.presses_waiting() {
            // Hovering never waits for a page to answer.
            out.push(self.deliver(pane, gesture));
            self.hover = Some(gesture.at);
            out.extend(self.tick(now));
            return out;
        }
        if let Action::Wheel { dx, dy } = gesture.action {
            let Some(purpose) = wheel_purpose(dx, dy) else {
                return out;
            };
            if let Some((_, Task::Point(last))) = self.queue.back_mut()
                && let Action::Wheel { dx: x, dy: y } = &mut last.action
                && last.at == gesture.at
            {
                *x = x.saturating_add(dx);
                *y = y.saturating_add(dy);
                return self.tick(now);
            }
            if self.queue.is_empty()
                && self.asking.is_none()
                && let Some(scroll) = &mut self.scroll
                && scroll.at == gesture.at
                && scroll.horizontal == (purpose == Purpose::ScrollX)
            {
                scroll.due = now.saturating_add(SETTLE_MS);
                scroll.again = true;
                let found = scroll.found.clone();
                out.push(self.deliver(pane, gesture));
                self.share(now, |_| Job::Wheel {
                    found: found.clone(),
                    dx,
                    dy,
                });
                out.extend(self.tick(now));
                return out;
            }
        }
        if let Some((_, Task::Point(last))) = self.queue.back_mut()
            && last.action == Action::Motion
            && gesture.action == Action::Motion
        {
            last.at = gesture.at;
            return self.tick(now);
        }
        if self.queue.len() >= 256 {
            // The leading page hangs. Its own input queue can decide.
            return vec![self.deliver(pane, gesture)];
        }
        self.queue.push_back((now, Task::Point(gesture)));
        out.extend(self.tick(now));
        out
    }

    fn presses_waiting(&self) -> bool {
        let waits = |task: &Task| {
            matches!(
                task,
                Task::Pan { .. }
                    | Task::Point(Gesture {
                        action: Action::Press | Action::Release,
                        ..
                    })
            )
        };
        self.asking.as_ref().is_some_and(|(_, task)| waits(task))
            || self.queue.iter().any(|(_, task)| waits(task))
    }

    /// The view has observed an actual one-finger movement beyond touch slop.
    pub fn begin_swipe(
        &mut self,
        now: u64,
        pane: usize,
        at: Point,
        moved: Point,
        horizontal: bool,
    ) -> Out {
        if self.stopped.is_some() || pane != self.leader || at == moved {
            return Vec::new();
        }
        self.queue.push_back((
            now,
            Task::Pan {
                at,
                to: moved,
                horizontal,
            },
        ));
        self.tick(now)
    }

    /// One explicit action from the comparison UI. The fixed sample only
    /// goes into a field that is empty in every pane that has it.
    pub fn sample_text(&mut self, now: u64, pane: usize, at: Point) -> Out {
        if self.stopped.is_some() || pane != self.leader {
            return Vec::new();
        }
        self.hover = None;
        self.sampled = false;
        self.queue.push_back((now, Task::Sample(at)));
        self.tick(now)
    }

    /// The leading pane took the sample.
    pub fn sampled(&self) -> bool {
        self.sampled
    }

    /// Put a pane that just rejoined at the same place on the page.
    pub fn realign(&mut self, now: u64, pane: usize) -> Out {
        if self.stopped.is_some() || pane == self.leader || pane >= self.count {
            return Vec::new();
        }
        let found = Found {
            hops: Vec::new(),
            sample: Sample {
                at: Point::default(),
                area: Area::WHOLE,
                target: Target::default(),
            },
        };
        self.queue.push_back((
            now,
            Task::Measure {
                found: Arc::new(found.root(0)),
                horizontal: false,
                only: Some(pane),
            },
        ));
        self.tick(now)
    }

    fn share(&mut self, now: u64, job: impl Fn(usize) -> Job) {
        let page = self.lanes[self.leader].place;
        for pane in self.followers() {
            let job = job(pane);
            let queue = &mut self.lanes[pane].queue;
            match (queue.back_mut().map(|work| &mut work.job), &job) {
                (Some(Job::Hover(old)), Job::Hover(new)) => {
                    *old = new.clone();
                    continue;
                }
                (Some(Job::Drag(old)), Job::Drag(new)) => {
                    *old = *new;
                    continue;
                }
                (
                    Some(Job::Wheel { found, dx, dy }),
                    Job::Wheel {
                        found: same,
                        dx: x,
                        dy: y,
                    },
                ) if Arc::ptr_eq(found, same) => {
                    *dx = dx.saturating_add(*x);
                    *dy = dy.saturating_add(*y);
                    continue;
                }
                _ => {}
            }
            if queue.len() >= 256 {
                queue.pop_front();
            }
            queue.push_back(Work {
                entered: now,
                next: now,
                page,
                job,
            });
        }
    }

    fn next_id(&mut self) -> NonZeroU32 {
        // Late replies can still arrive. Ids only repeat after 4 billion.
        self.next = self.next.checked_add(1).unwrap_or(1);
        NonZeroU32::new(self.next).unwrap()
    }

    pub fn viewport(&mut self) -> Option<Probe> {
        Some(Probe {
            id: self.next_id(),
            purpose: Purpose::Viewport,
            at: Point::default(),
            frame: Vec::new(),
            reveal: false,
            expected: None,
        })
    }

    pub fn tick(&mut self, now: u64) -> Out {
        let mut out = Vec::new();
        if self.stopped.is_some() {
            return out;
        }
        self.lead(now, &mut out);
        for pane in self.followers() {
            self.follow(now, pane, &mut out);
        }
        out
    }

    // The leading pane, one question at a time.
    fn lead(&mut self, now: u64, out: &mut Out) {
        if let Some((ask, _)) = &self.asking {
            if now.saturating_sub(ask.since) <= LEADER_MS {
                return;
            }
            let (_, task) = self.asking.take().unwrap();
            self.unanswered(now, task, Reason::Timeout, out);
        }
        while self.asking.is_none() {
            let Some((_, task)) = self.queue.pop_front() else {
                self.idle(now, out);
                return;
            };
            self.start(now, task, out);
        }
    }

    // Small corrections, once the user's own input is through.
    fn idle(&mut self, now: u64, out: &mut Out) {
        if let Some(at) = self.hover.take() {
            return self.start(
                now,
                Task::Point(Gesture {
                    at,
                    action: Action::Motion,
                }),
                out,
            );
        }
        if let Some(scroll) = &mut self.scroll
            && now >= scroll.due
        {
            let found = scroll.found.clone();
            let horizontal = scroll.horizontal;
            if scroll.again {
                // A native animation can finish after the first correction,
                // or coast through it in a follower. Look once more.
                scroll.again = false;
                scroll.due = now.saturating_add(VERIFY_SCROLL_MS);
            } else {
                self.scroll = None;
            }
            // A wheel at the end of a list moves the page around it, and a
            // wheel at the end of a frame moves the page that holds it.
            let mut regions = vec![found.clone()];
            let root = fingerprint("viewport");
            if found.sample.target.keys[0] != root {
                regions.push(Arc::new(found.root(found.hops.len())));
            }
            if !found.hops.is_empty() {
                regions.push(Arc::new(found.root(0)));
            }
            for found in regions {
                self.queue.push_back((
                    now,
                    Task::Measure {
                        found,
                        horizontal,
                        only: None,
                    },
                ));
            }
            return self.lead(now, out);
        }
        if let Some(choosing) = &mut self.choosing
            && now >= choosing.due
        {
            if now > choosing.until && !choosing.open {
                self.choosing = None;
                return;
            }
            choosing.due = now.saturating_add(CHOICE_MS);
            let found = choosing.found.clone();
            self.start(now, Task::Choice(found), out);
        }
    }

    fn start(&mut self, now: u64, task: Task, out: &mut Out) {
        let mut hops = Vec::new();
        let mut expected = None;
        let (purpose, at) = match &task {
            Task::Point(gesture) => match gesture.action {
                Action::Motion if self.held.is_some() => {
                    return self.drag(now, gesture.at, out);
                }
                Action::Motion => (Purpose::Hover, gesture.at),
                Action::Press if self.held.is_some() => return,
                Action::Press if self.choosing.as_ref().is_some_and(|c| c.open) => {
                    // This click lands in the open list, whatever the page
                    // shows underneath it.
                    if let Some(choosing) = &mut self.choosing {
                        choosing.open = false;
                        choosing.until = now.saturating_add(CLICK_MS);
                    }
                    return self.hold(now, *gesture, None, true, out);
                }
                Action::Press => (Purpose::Press, gesture.at),
                Action::Release => return self.release(now, gesture.at, out),
                Action::Wheel { dx, dy } => match wheel_purpose(dx, dy) {
                    Some(purpose) => (purpose, gesture.at),
                    None => return,
                },
                Action::Typed(typed) if typed.local => {
                    out.push(self.deliver(self.leader, *gesture));
                    return;
                }
                Action::Typed(typed) if self.choosing.as_ref().is_some_and(|c| c.open) => {
                    if let Some(choosing) = &mut self.choosing
                        && typed.presses
                    {
                        choosing.open = false;
                        choosing.until = now.saturating_add(CLICK_MS);
                    }
                    out.push(self.deliver(self.leader, *gesture));
                    return;
                }
                Action::Typed(_) | Action::Navigation(_) => {
                    if released(gesture.action)
                        && let Some(found) = self.key.take()
                    {
                        return self.typed(now, *gesture, found, out);
                    }
                    (Purpose::Keyboard, gesture.at)
                }
            },
            Task::Pan { at, horizontal, .. } => (
                if *horizontal {
                    Purpose::PanX
                } else {
                    Purpose::PanY
                },
                *at,
            ),
            Task::Measure {
                found, horizontal, ..
            } => {
                hops.clone_from(&found.hops);
                expected = Some(found.sample.target.clone());
                (
                    if *horizontal {
                        Purpose::MeasureX
                    } else {
                        Purpose::MeasureY
                    },
                    found.sample.at,
                )
            }
            Task::Choice(found) => {
                hops.clone_from(&found.hops);
                expected = Some(found.sample.target.clone());
                (Purpose::Choice, found.sample.at)
            }
            Task::Sample(at) => (Purpose::SampleField, *at),
        };
        let ask = Ask {
            id: self.next_id(),
            since: now,
            purpose,
            hops,
        };
        out.push(question(self.leader, &ask, purpose, at, expected));
        self.asking = Some((ask, task));
    }

    fn drag(&mut self, now: u64, at: Point, out: &mut Out) {
        let Some(held) = &mut self.held else { return };
        held.moved |= at.x.abs_diff(held.at.x) > SLACK || at.y.abs_diff(held.at.y) > SLACK;
        let (from, touch, moved, local) = (held.at, held.touch, held.moved, held.local);
        out.push(if touch {
            slide(self.leader, from, at, false)
        } else {
            self.deliver(
                self.leader,
                Gesture {
                    at,
                    action: Action::Motion,
                },
            )
        });
        if moved && !local {
            self.share(now, |_| Job::Drag(at));
        }
    }

    fn release(&mut self, now: u64, at: Point, out: &mut Out) {
        let Some(held) = self.held.take() else { return };
        out.push(if held.touch {
            slide(self.leader, held.at, at, true)
        } else {
            self.deliver(
                self.leader,
                Gesture {
                    at,
                    action: Action::Release,
                },
            )
        });
        if held.touch
            && let Some(scroll) = &mut self.scroll
        {
            scroll.due = now.saturating_add(SWIPE_SETTLE_MS);
            scroll.again = true;
        }
        if held.local {
            return;
        }
        // A click stays on the control it began on, even if that control
        // moved under the pointer in one of the panes.
        let to = if held.moved || held.touch {
            at
        } else {
            held.at
        };
        let page = self.lanes[self.leader].place;
        for pane in self.followers() {
            let lane = &mut self.lanes[pane];
            let mut owes = false;
            for (_, press) in &mut lane.owed {
                if press.number == held.number {
                    press.clicked = !held.moved;
                    owes = true;
                }
            }
            if owes {
                if held.moved {
                    lane.owed.retain(|(_, press)| press.number != held.number);
                    lane.missed = Some(Reason::Control);
                }
                continue;
            }
            lane.queue.push_back(Work {
                entered: now,
                next: now,
                page,
                job: Job::Release(to),
            });
        }
    }

    fn hold(
        &mut self,
        now: u64,
        gesture: Gesture,
        found: Option<Arc<Found>>,
        local: bool,
        out: &mut Out,
    ) {
        self.presses = self.presses.wrapping_add(1);
        let number = self.presses;
        out.push(self.deliver(self.leader, gesture));
        self.key = None;
        self.hover = None;
        self.scroll = None;
        self.held = Some(Held {
            number,
            at: gesture.at,
            area: found.as_ref().map_or(Area::WHOLE, |found| found.area()),
            moved: false,
            touch: false,
            local,
        });
        if local {
            return;
        }
        let Some(found) = found else {
            self.mark = Some((number, gesture.at));
            self.held.as_mut().unwrap().local = true;
            for pane in self.followers() {
                self.lanes[pane].missed = Some(Reason::Layout);
            }
            return;
        };
        self.mark = Some((number, gesture.at));
        let wait = if found.sample.target.is(Target::CONSENT) {
            CONSENT_MS
        } else {
            CLICK_MS
        };
        self.share(now, |_| {
            Job::Press(Press {
                found: found.clone(),
                number,
                clicked: false,
                until: now.saturating_add(wait),
                next: now,
                tries: 0,
            })
        });
    }

    // The leading page didn't name the control. Its user still acted there.
    fn unanswered(&mut self, now: u64, task: Task, reason: Reason, out: &mut Out) {
        match task {
            Task::Point(gesture) => match gesture.action {
                Action::Motion => {}
                Action::Press => self.hold(now, gesture, None, false, out),
                _ => out.push(self.deliver(self.leader, gesture)),
            },
            Task::Pan { at, to, .. } => {
                // A slider or another control. Drag it from the exact start.
                self.queue.push_front((
                    now,
                    Task::Point(Gesture {
                        at: to,
                        action: Action::Motion,
                    }),
                ));
                self.queue.push_front((
                    now,
                    Task::Point(Gesture {
                        at,
                        action: Action::Press,
                    }),
                ));
            }
            Task::Measure { .. } => {}
            Task::Choice(_) => {
                if reason == Reason::Control {
                    self.choosing = None;
                }
            }
            Task::Sample(_) => self.kept = Some(reason),
        }
    }

    pub fn answer(&mut self, now: u64, pane: usize, reply: Reply) -> Out {
        let mut out = Vec::new();
        if self.stopped.is_some() || pane >= self.count {
            return out;
        }
        if pane == self.leader {
            if self
                .asking
                .as_ref()
                .is_some_and(|(ask, _)| ask.id == reply.id())
            {
                self.told(now, reply, &mut out);
            } else {
                return out;
            }
        } else if self.lanes[pane]
            .asking
            .as_ref()
            .is_some_and(|(ask, _)| ask.id == reply.id())
        {
            self.matched(now, pane, reply, &mut out);
        } else {
            return out;
        }
        out.extend(self.tick(now));
        out
    }

    fn told(&mut self, now: u64, reply: Reply, out: &mut Out) {
        let (mut ask, task) = self.asking.take().unwrap();
        let sample = match reply {
            Reply::Frame {
                frame,
                area,
                at,
                target,
                ..
            } if ask.hops.len() < MAX_FRAMES
                && !matches!(task, Task::Measure { .. } | Task::Choice(_)) =>
            {
                ask.hops.push(Hop {
                    frame,
                    area,
                    target,
                });
                ask.id = self.next_id();
                out.push(question(self.leader, &ask, ask.purpose, at, None));
                self.asking = Some((ask, task));
                return;
            }
            reply => match reply.hit() {
                Ok(sample) => sample,
                Err(reason) => return self.unanswered(now, task, reason, out),
            },
        };
        let found = Arc::new(Found {
            hops: ask.hops,
            sample,
        });
        let target = &found.sample.target;
        match task {
            Task::Point(gesture) => match gesture.action {
                Action::Motion => {
                    self.lanes.iter_mut().for_each(|lane| {
                        lane.queue.retain(|work| !matches!(work.job, Job::Hover(_)))
                    });
                    self.share(now, |_| Job::Hover(found.clone()));
                }
                // These pages can hold real sign-ins. Ask before a click on a
                // password, or on the button that would send one.
                Action::Press if target.is(Target::SECRET) || target.is(Target::GUARD) => {
                    out.extend(self.stop(self.leader, Reason::Sensitive));
                }
                Action::Press => {
                    let select = target.is(Target::SELECT);
                    self.kept = None;
                    if select {
                        self.choosing = Some(Choosing {
                            found: found.clone(),
                            open: true,
                            due: now.saturating_add(CHOICE_MS),
                            until: now.saturating_add(CLICK_MS),
                        });
                    }
                    self.hold(now, gesture, Some(found), select, out);
                }
                Action::Wheel { dx, dy } => {
                    out.push(self.deliver(self.leader, gesture));
                    self.scroll = Some(Scroll {
                        found: found.clone(),
                        at: gesture.at,
                        horizontal: wheel_purpose(dx, dy) == Some(Purpose::ScrollX),
                        due: now.saturating_add(SETTLE_MS),
                        again: true,
                    });
                    for lane in &mut self.lanes {
                        lane.wheel = None;
                    }
                    self.share(now, |_| Job::Wheel {
                        found: found.clone(),
                        dx,
                        dy,
                    });
                }
                Action::Typed(_) | Action::Navigation(_) => {
                    self.typed(now, gesture, found, out);
                }
                Action::Release => {}
            },
            Task::Pan { at, to, horizontal } => {
                self.presses = self.presses.wrapping_add(1);
                out.push(self.deliver(
                    self.leader,
                    Gesture {
                        at,
                        action: Action::Press,
                    },
                ));
                out.push(slide(self.leader, at, to, false));
                self.held = Some(Held {
                    number: self.presses,
                    at,
                    area: found.area(),
                    moved: true,
                    touch: true,
                    local: false,
                });
                self.scroll = Some(Scroll {
                    found: found.clone(),
                    at,
                    horizontal,
                    due: u64::MAX,
                    again: true,
                });
                self.share(now, |_| Job::Pan {
                    from: at,
                    found: found.clone(),
                    horizontal,
                    to,
                    release: false,
                });
            }
            Task::Measure {
                found: old,
                horizontal,
                only,
            } => {
                // Keep the way to the region the leader scrolled.
                let found = Arc::new(Found {
                    hops: old.hops.clone(),
                    sample: found.sample.clone(),
                });
                let page = self.lanes[self.leader].place;
                for pane in self.followers().filter(|&i| only.is_none_or(|n| n == i)) {
                    self.lanes[pane].queue.push_back(Work {
                        entered: now,
                        next: now,
                        page,
                        job: Job::Align {
                            found: found.clone(),
                            horizontal,
                        },
                    });
                }
            }
            Task::Choice(old) => {
                let changed = old.sample.target.state != target.state;
                if let Some(choosing) = &mut self.choosing
                    && changed
                {
                    let mut next = (*old).clone();
                    next.sample.target.state = target.state;
                    let next = Arc::new(next);
                    choosing.found = next.clone();
                    self.share(now, |_| Job::Choose(next.clone()));
                }
            }
            Task::Sample(_) => {
                let id = self.next_id();
                out.push(Instruction {
                    pane: self.leader,
                    command: Command::Inspect(Probe {
                        id,
                        at: found.sample.at,
                        purpose: Purpose::InsertSample,
                        frame: path(&found.hops),
                        reveal: false,
                        expected: Some(target.clone()),
                    }),
                });
                self.sampled = true;
                self.kept = None;
                self.share(now, |_| Job::Sample(found.clone()));
            }
        }
    }

    fn typed(&mut self, now: u64, gesture: Gesture, found: Arc<Found>, out: &mut Out) {
        let target = &found.sample.target;
        let (submits, presses, down) = match gesture.action {
            Action::Typed(typed) => (typed.submits, typed.presses, typed.down),
            _ => (false, false, true),
        };
        // Enter would send the form, just like its button.
        if submits && target.is(Target::GUARD) {
            out.extend(self.stop(self.leader, Reason::Sensitive));
            return;
        }
        out.push(self.deliver(self.leader, gesture));
        self.key = down.then(|| found.clone());
        if target.is(Target::SECRET) {
            self.kept = Some(Reason::Sensitive);
            return;
        }
        self.kept = None;
        if target.is(Target::SELECT)
            && !matches!(gesture.action, Action::Navigation(Key::Tab | Key::BackTab))
        {
            // Keep the option from before the first key. A later key-up would
            // otherwise hide what changed since.
            let found = self
                .choosing
                .take()
                .map(|choosing| choosing.found)
                .filter(|old| old.sample.target.keys == target.keys && old.hops == found.hops)
                .unwrap_or(found);
            self.choosing = Some(Choosing {
                found,
                open: presses && down,
                due: now.saturating_add(CHOICE_MS),
                until: now.saturating_add(CLICK_MS),
            });
            return;
        }
        if target.unfocused() {
            // Arrows, Space and Page Down move the page itself.
            self.scroll = Some(Scroll {
                found: Arc::new(found.root(found.hops.len())),
                at: gesture.at,
                horizontal: false,
                due: now.saturating_add(SWIPE_SETTLE_MS),
                again: true,
            });
        }
        self.share(now, |_| Job::Type {
            found: found.clone(),
            gesture,
        });
    }

    // One of the other panes, one question at a time.
    fn follow(&mut self, now: u64, pane: usize, out: &mut Out) {
        if let Some((ask, _)) = &self.lanes[pane].asking {
            if now.saturating_sub(ask.since) <= FOLLOWER_MS {
                return;
            }
            let (_, work) = self.lanes[pane].asking.take().unwrap();
            self.failed(now, pane, work, Reason::Timeout, out);
        }
        while self.lanes[pane].asking.is_none() {
            let lead = self.lanes[self.leader].place;
            let lane = &mut self.lanes[pane];
            let here = lane.place;
            let allowed = |page: Place| here.ready && here.origin == page.origin;
            lane.owed.retain(|(_, press)| {
                let keep = now < press.until;
                if !keep {
                    lane.missed.get_or_insert(Reason::Control);
                }
                keep
            });
            if let Some(i) = lane
                .owed
                .iter()
                .position(|(page, press)| now >= press.next && allowed(*page))
            {
                let (page, press) = lane.owed.remove(i);
                let work = Work {
                    entered: now,
                    next: now,
                    page,
                    job: Job::Press(press),
                };
                self.ask(now, pane, work, out);
                continue;
            }
            let Some(work) = lane.queue.front() else {
                return;
            };
            // It already went where the click leads.
            let passed = here.address != work.page.address && here.address == lead.address;
            if passed && !matches!(work.job, Job::Align { .. }) {
                let consent = matches!(&work.job, Job::Press(press)
                    if press.found.sample.target.is(Target::CONSENT));
                if !consent {
                    if matches!(work.job, Job::Release(_)) {
                        lane.grip = None;
                    }
                    lane.queue.pop_front();
                    continue;
                }
            }
            if !allowed(work.page) {
                if !work.job.lasting() {
                    lane.queue.pop_front();
                    continue;
                }
                if now.saturating_sub(work.entered) > PAGE_MS {
                    let work = lane.queue.pop_front().unwrap();
                    if !matches!(work.job, Job::Release(_)) {
                        lane.missed = Some(Reason::Page);
                    }
                    continue;
                }
                return;
            }
            if now < work.next {
                return;
            }
            let work = lane.queue.pop_front().unwrap();
            match work.job {
                Job::Drag(at) => {
                    if let Some(grip) = lane.grip.filter(|grip| !grip.idle) {
                        out.push(if grip.touch {
                            slide(pane, grip.start(), at, false)
                        } else {
                            self.deliver(
                                pane,
                                Gesture {
                                    at: grip.source.carry(at, grip.area),
                                    action: Action::Motion,
                                },
                            )
                        });
                    }
                }
                Job::Release(at) => {
                    if let Some(grip) = lane.grip.take().filter(|grip| !grip.idle) {
                        out.push(if grip.touch {
                            slide(pane, grip.start(), at, true)
                        } else {
                            let source = grip.source.carry(at, grip.area);
                            self.deliver(
                                pane,
                                Gesture {
                                    at: source,
                                    action: Action::Release,
                                },
                            )
                        });
                    }
                }
                Job::Wheel { dx, dy, .. } if lane.wheel.is_some() => {
                    let at = lane.wheel.unwrap();
                    out.push(self.deliver(
                        pane,
                        Gesture {
                            at,
                            action: Action::Wheel { dx, dy },
                        },
                    ));
                }
                // The key is already down in the right field. Letting it go
                // needs no second look.
                Job::Type { gesture, .. } if lane.typing && released(gesture.action) => {
                    lane.typing = false;
                    out.push(self.deliver(pane, gesture));
                }
                _ => self.ask(now, pane, work, out),
            }
        }
    }

    fn ask(&mut self, now: u64, pane: usize, work: Work, out: &mut Out) {
        let ask = Ask {
            id: self.next_id(),
            since: now,
            purpose: work.job.goal().expect("a job with a target").1,
            hops: Vec::new(),
        };
        out.push(search(pane, &ask, &work.job));
        self.lanes[pane].asking = Some((ask, work));
    }

    fn matched(&mut self, now: u64, pane: usize, reply: Reply, out: &mut Out) {
        let (mut ask, mut work) = self.lanes[pane].asking.take().unwrap();
        let depth = ask.hops.len();
        let wanted = work.job.goal().unwrap().0.hops.len();
        let sample = match reply {
            Reply::Frame {
                frame,
                area,
                target,
                ..
            } if depth < wanted => {
                ask.hops.push(Hop {
                    frame,
                    area,
                    target,
                });
                ask.id = self.next_id();
                out.push(search(pane, &ask, &work.job));
                self.lanes[pane].asking = Some((ask, work));
                return;
            }
            reply => match reply.hit() {
                Ok(sample) if depth == wanted => sample,
                Ok(_) => return self.failed(now, pane, work, Reason::Control, out),
                Err(reason) => return self.failed(now, pane, work, reason, out),
            },
        };
        let found = Found {
            hops: ask.hops,
            sample,
        };
        // The renderer compares origins too. Neither side alone decides
        // whether a click or a key may reach this page.
        if work.job.goal().unwrap().0.sample.target.origin != found.sample.target.origin {
            return self.failed(now, pane, work, Reason::Page, out);
        }
        // Nor does a page get a click or Enter on a form the leading page
        // didn't show as private.
        let have = &found.sample.target;
        let private = match &work.job {
            Job::Press(_) => have.is(Target::SECRET) || have.is(Target::GUARD),
            Job::Type { gesture, .. } => {
                have.is(Target::SECRET)
                    || have.is(Target::GUARD)
                        && matches!(gesture.action, Action::Typed(typed) if typed.submits)
            }
            _ => false,
        };
        if private {
            return self.failed(now, pane, work, Reason::Sensitive, out);
        }
        let at = found.at();
        match &mut work.job {
            Job::Hover(_) => out.push(self.deliver(
                pane,
                Gesture {
                    at,
                    action: Action::Motion,
                },
            )),
            Job::Press(press) => {
                let (want, have) = (&press.found.sample.target, &found.sample.target);
                // This pane may already show the result of the click.
                let idle = want.state != [0; 2] && have.state != [0; 2] && want.state != have.state;
                if !idle {
                    out.push(self.deliver(
                        pane,
                        Gesture {
                            at,
                            action: Action::Press,
                        },
                    ));
                }
                if press.clicked {
                    if !idle {
                        out.push(self.deliver(
                            pane,
                            Gesture {
                                at,
                                action: Action::Release,
                            },
                        ));
                    }
                } else {
                    // Map the point where the leader pressed onto the exact
                    // point that was just tested here.
                    let source = self
                        .held
                        .as_ref()
                        .filter(|held| held.number == press.number)
                        .map_or_else(|| press.found.area(), |held| held.area);
                    let mut area = found.area();
                    let moved = source.carry(press.found.at(), area);
                    area.0[0] += i32::from(at.x) - i32::from(moved.x);
                    area.0[1] += i32::from(at.y) - i32::from(moved.y);
                    self.lanes[pane].grip = Some(Grip {
                        area,
                        source,
                        idle,
                        touch: false,
                    });
                }
                // The user has moved on. An older click that still waits for
                // its control would come as a surprise now.
                self.lanes[pane]
                    .owed
                    .retain(|(_, old)| old.found.sample.target.is(Target::CONSENT));
                self.joined(pane);
            }
            Job::Wheel { dx, dy, .. } => {
                self.lanes[pane].wheel = Some(at);
                out.push(self.deliver(
                    pane,
                    Gesture {
                        at,
                        action: Action::Wheel { dx: *dx, dy: *dy },
                    },
                ));
            }
            Job::Type {
                found: want,
                gesture,
            } => {
                let (want, have) = (want.sample.target.state, found.sample.target.state);
                let toggles = matches!(gesture.action, Action::Typed(typed) if typed.presses);
                let idle = toggles && want != [0; 2] && have != [0; 2] && want != have;
                if !idle {
                    out.push(self.deliver(pane, Gesture { at, ..*gesture }));
                }
                self.lanes[pane].typing = !idle && !released(gesture.action);
                self.lanes[pane].lost_field = false;
                self.joined(pane);
            }
            Job::Pan {
                from, to, release, ..
            } => {
                out.push(self.deliver(
                    pane,
                    Gesture {
                        at,
                        action: Action::Press,
                    },
                ));
                let grip = Grip {
                    area: found.area(),
                    source: Area([from.x.into(), from.y.into(), 0, 0]),
                    idle: false,
                    touch: true,
                };
                out.push(slide(pane, *from, *to, *release));
                if !*release {
                    self.lanes[pane].grip = Some(grip);
                }
            }
            Job::Choose(_) => self.joined(pane),
            Job::Align { .. } => {}
            Job::Sample(_) => {
                let id = self.next_id();
                out.push(Instruction {
                    pane,
                    command: Command::Inspect(Probe {
                        id,
                        at: found.sample.at,
                        purpose: Purpose::InsertSample,
                        frame: path(&found.hops),
                        reveal: false,
                        expected: Some(found.sample.target.clone()),
                    }),
                });
                self.joined(pane);
            }
            Job::Drag(_) | Job::Release(_) => {}
        }
    }

    fn joined(&mut self, pane: usize) {
        self.lanes[pane].missed = None;
    }

    fn failed(&mut self, now: u64, pane: usize, mut work: Work, reason: Reason, out: &mut Out) {
        let lane = &mut self.lanes[pane];
        match &mut work.job {
            Job::Press(press) => {
                // A release may already be waiting behind this press.
                if let Some(i) = lane
                    .queue
                    .iter()
                    .position(|next| matches!(next.job, Job::Press(_) | Job::Release(_)))
                    && matches!(lane.queue[i].job, Job::Release(_))
                {
                    lane.queue.remove(i);
                    press.clicked = true;
                    if lane
                        .queue
                        .iter()
                        .any(|work| matches!(work.job, Job::Drag(_)))
                    {
                        lane.queue.retain(|work| !matches!(work.job, Job::Drag(_)));
                        lane.missed = Some(reason);
                        return;
                    }
                }
                let target = &press.found.sample.target;
                if target.is(Target::LABELLED) && reason != Reason::Sensitive && now < press.until {
                    press.next = now.saturating_add(RETRY_MS);
                    press.tries += 1;
                    if lane.owed.len() >= 4 {
                        lane.owed.remove(0);
                    }
                    lane.owed.push((work.page, press.clone()));
                } else {
                    lane.missed = Some(reason);
                }
            }
            Job::Type { .. } => {
                lane.typing = false;
                let wait = if lane.lost_field || reason == Reason::Sensitive {
                    0
                } else {
                    FIELD_MS
                };
                if now.saturating_sub(work.entered) < wait {
                    work.next = now.saturating_add(RETRY_MS / 2);
                    lane.queue.push_front(work);
                } else {
                    lane.lost_field = true;
                    lane.missed = Some(reason);
                }
            }
            Job::Choose(_) => {
                if now.saturating_sub(work.entered) < FIELD_MS {
                    work.next = now.saturating_add(RETRY_MS);
                    lane.queue.push_front(work);
                } else {
                    lane.missed = Some(reason);
                }
            }
            Job::Wheel { found, dx, dy } => {
                // No such list here. Let the page under the same point take
                // it. The correction afterwards lines up what it can.
                let at = found.at();
                lane.wheel = Some(at);
                let action = Action::Wheel { dx: *dx, dy: *dy };
                out.push(self.deliver(pane, Gesture { at, action }));
            }
            Job::Sample(_) => lane.missed = Some(reason),
            Job::Hover(_)
            | Job::Align { .. }
            | Job::Pan { .. }
            | Job::Drag(_)
            | Job::Release(_) => {}
        }
    }
}

fn released(action: Action) -> bool {
    matches!(action, Action::Typed(typed) if !typed.down)
}

fn path(hops: &[Hop]) -> Vec<FrameRef> {
    hops.iter().map(|hop| hop.frame).collect()
}

fn question(
    pane: usize,
    ask: &Ask,
    purpose: Purpose,
    at: Point,
    expected: Option<Target>,
) -> Instruction {
    Instruction {
        pane,
        command: Command::Inspect(Probe {
            id: ask.id,
            at,
            purpose,
            frame: path(&ask.hops),
            reveal: false,
            expected,
        }),
    }
}

/// The next step towards a control in a follower. Go through its copy of
/// each frame first.
fn search(pane: usize, ask: &Ask, job: &Job) -> Instruction {
    let (found, purpose) = job.goal().expect("a job with a target");
    let reveal = matches!(job, Job::Press(_) | Job::Type { .. });
    let (purpose, target) = match found.hops.get(ask.hops.len()) {
        Some(hop) => (Purpose::Frame, &hop.target),
        None => (purpose, &found.sample.target),
    };
    let mut expected = target.clone();
    if !matches!(purpose, Purpose::Press) {
        expected.nest.clear();
    }
    Instruction {
        pane,
        command: Command::Inspect(Probe {
            id: ask.id,
            at: target.spot,
            purpose,
            frame: path(&ask.hops),
            reveal,
            expected: Some(expected),
        }),
    }
}

fn slide(pane: usize, from: Point, to: Point, release: bool) -> Instruction {
    Instruction {
        pane,
        command: Command::Slide { from, to, release },
    }
}
