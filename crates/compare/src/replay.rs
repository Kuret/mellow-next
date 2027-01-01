//! One pane leads. It always gets the input the user gives it. In
//! [`Mode::Follow`] the others scroll along with it, and take over its cookie
//! choices. In [`Mode::Mirror`] every other pane looks for the same control on
//! its own page and follows at its own pace. A pane that missed a click or a
//! key there gets no more of them until both show a new page. Nothing here
//! waits for the slowest engine.
use super::gate::{Draft, Grant};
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
/// A cookie dialog can open seconds later in one engine than in another. That
/// is as long as a page gets to load. Later than that, the user is busy with
/// something else, and nobody expects a click any more.
const CONSENT_MS: u64 = PAGE_MS;
/// A button that slides in is somewhere else in the next frame.
const LOOK_MS: u64 = 48;
/// A press can wait in the queue of a busy page before it counts.
const LAND_MS: u64 = 700;
const SETTLE_MS: u64 = 240;
const SWIPE_SETTLE_MS: u64 = 680;
const VERIFY_SCROLL_MS: u64 = 180;
/// When to ask again if a page still moves, and when to stop waiting.
const REST_MS: u64 = 60;
const RESTLESS_MS: u64 = 2000;
const CHOICE_MS: u64 = 200;
/// A page that is busy for longer didn't show what it did with a key.
const HEARD_MS: u64 = 900;
/// How often the others get the place of a page that moves by itself.
const LIVE_MS: u64 = 80;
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
    /// Writes something. It may only go where the leading page put it.
    pub text: bool,
    /// Scrolls the page or closes what is open, such as Page Down, Space and
    /// Escape. Nothing else is for a page where no field has focus.
    pub moves: bool,
    /// An unfinished composition belongs to the leading pane alone.
    pub local: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Motion,
    Press,
    Release,
    /// The notches of a mouse wheel, as a distance in pixels. Each engine has
    /// an animation of its own for these.
    Wheel {
        dx: i16,
        dy: i16,
    },
    /// A small step of a touchpad, with its momentum. It moves right away.
    Glide {
        dx: i16,
        dy: i16,
    },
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
    /// Another number for every document the pane has shown.
    pub document: u64,
    /// Shows a current frame and can take input.
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Linked,
    /// Still looking for the control, or waiting for its page.
    Waiting,
    /// Missed a cookie choice. Nothing that comes next depends on it.
    Diverged(Reason),
    /// Missed something else. Its page can be about another item now, so it
    /// gets no click and no key until both panes show a new page, or until the
    /// user links them again.
    LeftOut(Reason),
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
    /// A cookie choice in a frame. That frame can belong to any page of the
    /// site, so the answer may still be given on the next one.
    fn roams(&self) -> bool {
        self.sample.target.is(Target::CONSENT) && !self.hops.is_empty()
    }

    /// The point in the document that holds the frame at this depth. None if
    /// it is scrolled out of sight there, or clipped by a frame.
    fn through(&self, depth: usize) -> Option<Point> {
        self.hops[depth..]
            .iter()
            .rev()
            .try_fold(self.sample.at, |at, hop| hop.area.shows(at))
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
                ..Sample::default()
            },
        }
    }
}

/// A question to one pane, asked again in each frame on the way down.
#[derive(Clone, Debug)]
struct Ask {
    id: NonZeroU32,
    since: u64,
    purpose: Purpose,
    hops: Vec<Hop>,
    /// The control is known. This only checks that nothing lies over the
    /// frames around it.
    cover: Option<(Found, NonZeroU32)>,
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
        pace: Pace,
        since: u64,
    },
    Choice(Arc<Found>),
    Sample(Point),
    /// The leading page got this key. See what it did with it.
    Heard {
        since: u64,
        page: Place,
        found: Arc<Found>,
        gesture: Gesture,
    },
}

#[derive(Clone, Debug)]
enum Job {
    Hover(Arc<Found>),
    Press(Press),
    Drag(Point),
    Release(Point),
    Wheel {
        found: Arc<Found>,
        roll: Roll,
    },
    Type {
        found: Arc<Found>,
        gesture: Gesture,
    },
    Align {
        found: Arc<Found>,
        horizontal: bool,
        pace: Pace,
    },
    Choose(Arc<Found>),
    /// See if the press that followed from this answer got to its control.
    Landed(NonZeroU32, Vec<FrameRef>),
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
            Self::Press(_)
                | Self::Type { .. }
                | Self::Choose(_)
                | Self::Release(_)
                | Self::Landed(..)
        )
    }

    /// Changes nothing on a page, so it can go ahead of a click that waits.
    fn drifts(&self) -> bool {
        matches!(
            self,
            Self::Hover(_) | Self::Wheel { .. } | Self::Align { .. }
        )
    }

    /// A cookie dialog opens when it likes. What comes after it doesn't wait
    /// for it, and says nothing about it.
    fn consents(&self) -> bool {
        matches!(self, Self::Press(press) if Grant::asks(&press.found.sample.target))
    }

    fn goal(&self) -> Option<(&Arc<Found>, Purpose)> {
        let axis = |horizontal: &bool, x, y| if *horizontal { x } else { y };
        Some(match self {
            Self::Hover(found) => (found, Purpose::Hover),
            Self::Press(press) => (&press.found, Purpose::Press),
            Self::Wheel { found, roll } => (found, roll.purpose().unwrap_or(Purpose::ScrollY)),
            Self::Type { found, .. } => (found, Purpose::Keyboard),
            Self::Align {
                found, horizontal, ..
            } => (found, axis(horizontal, Purpose::AlignX, Purpose::AlignY)),
            Self::Choose(found) => (found, Purpose::Choose),
            Self::Pan {
                found, horizontal, ..
            } => (found, axis(horizontal, Purpose::PanX, Purpose::PanY)),
            Self::Sample(found) => (found, Purpose::SampleField),
            Self::Drag(_) | Self::Release(_) | Self::Landed(..) => return None,
        })
    }
}

/// How far to scroll, and if a wheel or a touchpad says so.
#[derive(Clone, Copy, Debug)]
struct Roll {
    dx: i16,
    dy: i16,
    glides: bool,
}

impl Roll {
    fn of(action: Action) -> Option<Self> {
        let (dx, dy, glides) = match action {
            Action::Wheel { dx, dy } => (dx, dy, false),
            Action::Glide { dx, dy } => (dx, dy, true),
            _ => return None,
        };
        Some(Self { dx, dy, glides })
    }

    fn action(self) -> Action {
        let Self { dx, dy, glides } = self;
        if glides {
            Action::Glide { dx, dy }
        } else {
            Action::Wheel { dx, dy }
        }
    }

    fn purpose(self) -> Option<Purpose> {
        if self.dx.unsigned_abs() > self.dy.unsigned_abs() {
            Some(Purpose::ScrollX)
        } else {
            (self.dy != 0).then_some(Purpose::ScrollY)
        }
    }

    /// Two steps of the same kind are one larger step.
    fn add(&mut self, other: Self) -> bool {
        if self.glides == other.glides {
            self.dx = self.dx.saturating_add(other.dx);
            self.dy = self.dy.saturating_add(other.dy);
        }
        self.glides == other.glides
    }
}

/// How the others get to the place of the leading page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pace {
    /// At once, as on a page that just opened.
    Jump,
    /// Along with a page that moves by itself, such as after Page Down.
    Live,
    /// A small correction, after both pages stand still. Before that, an
    /// animation would go on from the corrected place and end somewhere else.
    Rest,
}

impl Pace {
    fn apply(self, target: &mut Target) {
        target.flags &= !(Target::GLIDES | Target::RESTS);
        target.flags |= match self {
            Self::Jump => 0,
            Self::Live => Target::GLIDES,
            Self::Rest => Target::GLIDES | Target::RESTS,
        };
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
    /// Where the control was at the first look.
    seen: Option<Area>,
}

#[derive(Clone, Debug)]
struct Work {
    entered: u64,
    next: u64,
    /// Where the leader was when the user acted.
    page: Place,
    /// The last answer about it in this pane.
    answer: Option<NonZeroU32>,
    job: Job,
}

/// The control a pane holds down, and where the leader holds its own.
#[derive(Clone, Copy, Debug)]
struct Grip {
    answer: NonZeroU32,
    area: Area,
    source: Area,
    /// The press it belongs to, and why it may be given.
    number: u32,
    grant: Option<Grant>,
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
    /// The frames around the control that was pressed last.
    pressed: Vec<FrameRef>,
    owed: Vec<(Place, Press)>,
    wheel: Option<(Point, NonZeroU32)>,
    /// This pane got the last key that went down.
    typing: Option<NonZeroU32>,
    /// The page and its count of keys, before it got the last one.
    beat: Option<([u32; 2], u32)>,
    /// What was in front and in this pane at the last action.
    step: Option<Step>,
    /// The same for each frame that the user did something in.
    frames: VecDeque<FrameStep>,
    /// Recent input and the document it went to, in case that is gone.
    sent: VecDeque<(NonZeroU32, u64, Work)>,
    missed: Option<Reason>,
    apart: Option<Apart>,
    /// A press that this document never answered for. It can still arrive, so
    /// nothing else may be pressed here.
    unheard: Option<u64>,
}

/// This pane missed something that the user did on these two documents.
#[derive(Clone, Copy, Debug)]
struct Apart {
    reason: Reason,
    lead: u64,
    own: u64,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    address: u64,
    lead: u64,
    own: u64,
}

impl Step {
    /// The page in front moved on at the same address, and this one didn't.
    /// That is the next step of a form here, and the one before it there.
    fn behind(step: Option<Self>, here: Place, page: Place) -> bool {
        step.is_some_and(|step| {
            step.address == page.address && step.lead != page.document && step.own == here.document
        })
    }
}

#[derive(Clone, Debug)]
struct FrameStep {
    path: Vec<FrameRef>,
    lead: [u32; 2],
    /// Not known if this pane never answered from there.
    own: Option<[u32; 2]>,
}

impl Lane {
    /// From now on its page can show another selection, menu or contact than
    /// the one in front. Every next click that it can't get counts as well.
    fn leave(&mut self, page: Place, own: u64, reason: Reason) {
        self.apart = Some(Apart {
            reason: self.apart.map_or(reason, |apart| apart.reason),
            lead: page.document,
            own,
        });
        // A button that is down here still has to come up.
        let down = self.grip.is_some();
        self.queue
            .retain(|work| work.job.drifts() || down && matches!(work.job, Job::Release(_)));
        self.typing = None;
        self.beat = None;
    }

    fn miss(&mut self, page: Place, reason: Reason) {
        self.leave(page, self.place.document, reason);
    }

    /// Both show a new document, which starts without any of that.
    fn rejoin(&mut self, lead: Place) {
        if self
            .apart
            .is_some_and(|apart| apart.lead != lead.document && apart.own != self.place.document)
        {
            self.apart = None;
            self.step = None;
            self.frames.clear();
        }
    }

    /// Remember which two documents belong together, also if this pane can't
    /// follow what happened there.
    fn note(&mut self, page: Place) {
        if !Step::behind(self.step, self.place, page) {
            self.step = Some(Step {
                address: page.address,
                lead: page.document,
                own: self.place.document,
            });
        }
    }

    fn note_frame(&mut self, found: &Found) {
        let path = path(&found.hops);
        if path.is_empty() || self.frames.iter().any(|step| step.path == path) {
            return;
        }
        if self.frames.len() >= 16 {
            self.frames.pop_front();
        }
        self.frames.push_back(FrameStep {
            path,
            lead: found.sample.page,
            own: None,
        });
    }

    /// The same for a page inside a frame, which has no address here.
    fn frame_behind(&mut self, want: &Found, have: &Found) -> bool {
        self.note_frame(want);
        let path = path(&want.hops);
        let Some(step) = self.frames.iter_mut().find(|step| step.path == path) else {
            return false;
        };
        let own = have.sample.page;
        if step.lead != want.sample.page && step.own.is_none_or(|old| old == own) {
            step.own = Some(own);
            return true;
        }
        step.lead = want.sample.page;
        step.own = Some(own);
        false
    }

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
    /// The other panes sit this one out.
    local: bool,
    /// They still get this cookie choice, once it is a whole click.
    consent: Option<(Arc<Found>, Place)>,
}

/// What the other panes do with a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Others {
    Get,
    /// It changes nothing that they need to know about.
    Stay,
    Miss(Reason),
}

#[derive(Clone, Debug)]
struct Scroll {
    found: Arc<Found>,
    at: Point,
    horizontal: bool,
    due: u64,
    again: bool,
    /// Line up all the time until then. The others don't move by themselves.
    live: u64,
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
    mode: Mode,
    next: u32,
    presses: u32,
    stopped: Option<Stopped>,
    asking: Option<(Ask, Task)>,
    queue: VecDeque<(u64, Task)>,
    hover: Option<Point>,
    held: Option<Held>,
    scroll: Option<Scroll>,
    /// What to look at once the leading page stands still.
    rests: Vec<(u64, Task)>,
    choosing: Option<Choosing>,
    lanes: Vec<Lane>,
    mark: Option<(u32, Point)>,
    kept: Option<Reason>,
    /// Where the last key went down, until the next question.
    key: Option<Arc<Found>>,
    sampled: bool,
    /// Ask the leading pane nothing until then.
    wait: u64,
    /// One of the engines can't say safely which field has focus.
    keys_stay: bool,
    /// The last thing pressed in each pane was a link.
    links: Vec<bool>,
    consented: bool,
}

type Out = Vec<Draft>;

impl Replay {
    pub fn new(count: usize, leader: usize) -> Option<Self> {
        if !(2..=LIMIT).contains(&count) || leader >= count {
            return None;
        }
        Some(Self {
            count,
            leader,
            mode: Mode::default(),
            next: 0,
            presses: 0,
            stopped: None,
            asking: None,
            queue: VecDeque::new(),
            hover: None,
            held: None,
            scroll: None,
            rests: Vec::new(),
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
            wait: 0,
            keys_stay: false,
            links: vec![false; count],
            consented: false,
        })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The user chose this. Every comparison starts in [`Mode::Follow`], and
    /// goes back to it when the panes are used separately. What one mode
    /// started never carries on in the other.
    pub fn set_mode(&mut self, mode: Mode) -> Vec<Instruction> {
        let mut out = Vec::new();
        for pane in self.followers() {
            out.extend(self.let_go(pane));
            self.lanes[pane].clear();
        }
        if let Some(held) = &mut self.held {
            held.local = true;
            held.consent = None;
        }
        self.queue
            .retain(|(_, task)| matches!(task, Task::Point(_) | Task::Pan { .. }));
        self.choosing = None;
        self.mark = None;
        self.kept = None;
        self.key = None;
        self.mode = mode;
        self.gate(out)
    }

    fn gate(&self, out: Out) -> Vec<Instruction> {
        gate::pass(self.mode, self.leader, out)
    }

    /// A page wants a new window. True once if a link asked for it. Anything
    /// else could be a form, and its address says nothing about what it sent.
    pub fn followed_link(&mut self, pane: usize) -> bool {
        self.links.get_mut(pane).is_some_and(std::mem::take)
    }

    /// True once after a cookie choice that every pane gets.
    pub fn consented(&mut self) -> bool {
        std::mem::take(&mut self.consented)
    }

    /// Typing stays in the leading pane. Nobody else gets a key.
    pub fn keep_keys(&mut self) {
        self.keys_stay = true;
    }

    pub fn keeps_keys(&self) -> bool {
        self.keys_stay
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
            && self.rests.is_empty()
            && self.lanes.iter().all(Lane::idle)
    }

    /// A finger is scrolling the leading page.
    pub fn swiping(&self) -> bool {
        self.held.as_ref().is_some_and(|held| held.touch)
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
        if let Some(apart) = lane.apart {
            Link::LeftOut(apart.reason)
        } else if let Some(reason) = lane.missed {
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
                        || lane.apart.is_some()
                        || !lane.owed.is_empty()
                        || lane.queue.iter().any(|work| {
                            matches!(&work.job, Job::Press(press)
                                if press.number == number && press.tries > 0)
                        })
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

    pub fn stop(&mut self, pane: usize, reason: Reason) -> Vec<Instruction> {
        let out = self.halt(pane, reason);
        self.gate(out)
    }

    fn halt(&mut self, pane: usize, reason: Reason) -> Out {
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
                out.push(draft(pane, Command::Cancel));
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
        self.rests.clear();
        self.choosing = None;
        self.mark = None;
        self.kept = None;
        self.key = None;
        self.sampled = false;
        self.wait = 0;
    }

    /// Call when a pane shows a new document, or when its layout changes.
    /// A stale hit must never authorize a click in the replacement.
    pub fn invalidate(&mut self, pane: usize, reason: Reason) -> Vec<Instruction> {
        let out = self.replaced(pane, reason);
        self.gate(out)
    }

    fn replaced(&mut self, pane: usize, reason: Reason) -> Out {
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
            lane.typing = None;
            lane.beat = None;
            if reason == Reason::Page {
                lane.queue
                    .retain(|work| !matches!(work.job, Job::Landed(..)));
                lane.grip = None;
                lane.missed = None;
                lane.owed.retain(|(_, press)| press.found.roams());
            }
            return Vec::new();
        }
        self.mark = None;
        self.hover = None;
        self.scroll = None;
        self.rests.clear();
        self.key = None;
        let mut out = Vec::new();
        let pending = self
            .asking
            .take()
            .map(|(ask, task)| (ask.since, task))
            .into_iter()
            .chain(std::mem::take(&mut self.queue))
            .collect::<Vec<_>>();
        self.wait = 0;
        for (now, task) in pending {
            if let Task::Heard {
                page,
                found,
                gesture,
                ..
            } = task
            {
                self.heard(now, page, found, gesture, reason == Reason::Page, None);
                continue;
            }
            // Text keeps its order on the next page. A click doesn't mean
            // the same thing there.
            if let Task::Point(
                gesture @ Gesture {
                    action: Action::Typed(_) | Action::Navigation(_),
                    ..
                },
            ) = task
            {
                out.push(self.deliver(gesture));
            }
        }
        if reason == Reason::Page {
            self.choosing = None;
            self.kept = None;
        }
        if reason == Reason::Layout && self.held.take().is_some() {
            out.push(draft(self.leader, Command::Cancel));
            for pane in self.followers() {
                out.extend(self.let_go(pane));
            }
        }
        out
    }

    fn let_go(&mut self, pane: usize) -> Option<Draft> {
        let grip = self.lanes[pane].grip.take()?;
        (!grip.idle).then(|| draft(pane, Command::Cancel))
    }

    /// The click went somewhere that is only known in the leading page.
    /// Nobody else finishes it.
    fn withdraw(&mut self, held: &Held, reason: Option<Reason>, out: &mut Out) {
        let page = self.lanes[self.leader].place;
        for pane in self.followers() {
            let began = self.lanes[pane]
                .grip
                .is_some_and(|grip| grip.number == held.number);
            if began {
                out.extend(self.let_go(pane));
            }
            let lane = &mut self.lanes[pane];
            let ours = |job: &Job| {
                matches!(job, Job::Press(press) if press.number == held.number)
                    || matches!(job, Job::Drag(_))
            };
            lane.asking.take_if(|(_, work)| ours(&work.job));
            lane.queue.retain(|work| !ours(&work.job));
            lane.owed.retain(|(_, press)| press.number != held.number);
            // A press that came and went in both pages changes nothing. One
            // that a page never had could have opened something in the other.
            if let Some(reason) = reason.or((!began).then_some(Reason::Control)) {
                lane.miss(page, reason);
            }
        }
    }

    pub fn needs_decision(&self) -> bool {
        self.stopped.is_some_and(|s| s.reason != Reason::Paused)
    }

    pub fn separate(&mut self) {
        self.mode = Mode::default();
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

    fn deliver(&self, gesture: Gesture) -> Draft {
        draft(self.leader, Command::Deliver(gesture))
    }

    /// Input for another pane, for the page that gave this answer only.
    fn pass(&self, pane: usize, at: Point, action: Action, answer: NonZeroU32) -> Draft {
        Draft {
            answer: Some(answer),
            ..draft(pane, Command::Deliver(Gesture { at, action }))
        }
    }

    fn click(
        &self,
        pane: usize,
        at: Point,
        action: Action,
        answer: NonZeroU32,
        grant: Option<Grant>,
    ) -> Draft {
        Draft {
            grant,
            ..self.pass(pane, at, action, answer)
        }
    }

    /// The helper held this input back, because its page is no longer there.
    pub fn dropped(&mut self, now: u64, pane: usize, answer: NonZeroU32) -> Vec<Instruction> {
        let out = self.held_back(now, pane, answer);
        self.gate(out)
    }

    fn held_back(&mut self, now: u64, pane: usize, answer: NonZeroU32) -> Out {
        let mut out = Vec::new();
        if self.stopped.is_some() || pane == self.leader || pane >= self.count {
            return out;
        }
        let lane = &mut self.lanes[pane];
        lane.grip.take_if(|grip| grip.answer == answer);
        lane.typing.take_if(|id| *id == answer);
        lane.beat = None;
        let Some(i) = lane.sent.iter().position(|(id, ..)| *id == answer) else {
            return out;
        };
        let (_, own, mut work) = lane.sent.remove(i).unwrap();
        let (page, consents) = (work.page, work.job.consents());
        match &mut work.job {
            // A consent page can replace itself just before the click.
            Job::Press(press) if press.found.roams() => {
                press.clicked |= self
                    .held
                    .as_ref()
                    .is_none_or(|held| held.number != press.number);
                self.failed(now, pane, work, Reason::Page, &mut out);
            }
            _ if consents => lane.missed = Some(Reason::Page),
            _ => lane.leave(page, own, Reason::Page),
        }
        out
    }

    fn sent(&mut self, pane: usize, answer: NonZeroU32, work: &Work) {
        let lane = &mut self.lanes[pane];
        lane.note(work.page);
        if lane.sent.len() >= 8 {
            lane.sent.pop_front();
        }
        lane.sent
            .push_back((answer, lane.place.document, work.clone()));
    }

    /// Submit only genuine local inputs from the selected pane. The app
    /// provides a monotonic clock in milliseconds.
    pub fn input(&mut self, now: u64, pane: usize, gesture: Gesture) -> Vec<Instruction> {
        let out = self.took(now, pane, gesture);
        self.gate(out)
    }

    fn took(&mut self, now: u64, pane: usize, gesture: Gesture) -> Out {
        if self.stopped.is_some() || pane != self.leader {
            return Vec::new();
        }
        let mut out = Vec::new();
        if gesture.action == Action::Motion && self.held.is_none() && !self.presses_waiting() {
            // Hovering never waits for a page to answer.
            out.push(self.deliver(gesture));
            self.hover = Some(gesture.at);
            out.extend(self.ticked(now));
            return out;
        }
        if let Some(roll) = Roll::of(gesture.action) {
            if roll.purpose().is_none() {
                return out;
            }
            if let Some((_, Task::Point(last))) = self.queue.back_mut()
                && let Some(mut sum) = Roll::of(last.action)
                && last.at == gesture.at
                && sum.add(roll)
            {
                last.action = sum.action();
                return self.ticked(now);
            }
            if self.queue.is_empty()
                && self.asking.is_none()
                && self.roll_on(now, gesture, &mut out)
            {
                out.extend(self.ticked(now));
                return out;
            }
        }
        if let Some((_, Task::Point(last))) = self.queue.back_mut()
            && last.action == Action::Motion
            && gesture.action == Action::Motion
        {
            last.at = gesture.at;
            return self.ticked(now);
        }
        if self.queue.len() >= 256 {
            // The leading page hangs. Its own input queue can decide.
            return vec![self.deliver(gesture)];
        }
        self.queue.push_back((now, Task::Point(gesture)));
        out.extend(self.ticked(now));
        out
    }

    /// More of the same, for a list that the panes already found.
    fn roll_on(&mut self, now: u64, gesture: Gesture, out: &mut Out) -> bool {
        let Some(roll) = Roll::of(gesture.action) else {
            return false;
        };
        let horizontal = roll.purpose() == Some(Purpose::ScrollX);
        let Some(scroll) = &mut self.scroll else {
            return false;
        };
        if scroll.at != gesture.at || scroll.horizontal != horizontal {
            return false;
        }
        scroll.due = now.saturating_add(SETTLE_MS);
        scroll.again = true;
        let found = scroll.found.clone();
        self.stir();
        out.push(self.deliver(gesture));
        self.share(now, |_| Job::Wheel {
            found: found.clone(),
            roll,
        });
        true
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
    ) -> Vec<Instruction> {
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
    pub fn sample_text(&mut self, now: u64, pane: usize, at: Point) -> Vec<Instruction> {
        if self.stopped.is_some() || pane != self.leader || self.mode == Mode::Follow {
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
    pub fn realign(&mut self, now: u64, pane: usize) -> Vec<Instruction> {
        if self.stopped.is_some() || pane == self.leader || pane >= self.count {
            return Vec::new();
        }
        let found = Found {
            hops: Vec::new(),
            sample: Sample {
                at: Point::default(),
                area: Area::WHOLE,
                ..Sample::default()
            },
        };
        self.queue.push_back((
            now,
            Task::Measure {
                found: Arc::new(found.root(0)),
                horizontal: false,
                only: Some(pane),
                pace: Pace::Jump,
                since: now,
            },
        ));
        self.tick(now)
    }

    fn share(&mut self, now: u64, job: impl Fn(usize) -> Job) {
        self.share_from(now, self.lanes[self.leader].place, job);
    }

    fn share_from(&mut self, now: u64, page: Place, job: impl Fn(usize) -> Job) {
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
                    Some(Job::Wheel { found, roll }),
                    Job::Wheel {
                        found: same,
                        roll: more,
                    },
                ) if Arc::ptr_eq(found, same) => {
                    if roll.add(*more) {
                        continue;
                    }
                }
                _ => {}
            }
            if queue.len() >= 256 {
                let lane = &mut self.lanes[pane];
                if lane
                    .queue
                    .pop_front()
                    .is_some_and(|work| work.job.lasting())
                {
                    lane.miss(page, Reason::Timeout);
                }
            }
            self.lanes[pane].queue.push_back(Work {
                entered: now,
                next: now,
                page,
                answer: None,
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

    pub fn tick(&mut self, now: u64) -> Vec<Instruction> {
        let out = self.ticked(now);
        self.gate(out)
    }

    fn ticked(&mut self, now: u64) -> Out {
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
        if now < self.wait {
            return;
        }
        while self.asking.is_none() {
            let Some((_, task)) = self.queue.pop_front() else {
                self.idle(now, out);
                return;
            };
            if let Task::Point(gesture) = task
                && self.roll_on(now, gesture, out)
            {
                continue;
            }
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
            let pace = if now < scroll.live {
                Pace::Live
            } else {
                Pace::Rest
            };
            if now < scroll.live {
                scroll.due = now.saturating_add(LIVE_MS);
            } else if scroll.again {
                // What came into view can still change the page. Look once
                // more.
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
                        pace,
                        since: now,
                    },
                ));
            }
            return self.lead(now, out);
        }
        if let Some(i) = self.rests.iter().position(|(due, _)| now >= *due) {
            let (_, task) = self.rests.remove(i);
            return self.start(now, task, out);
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
                    return self.hold(now, *gesture, None, Others::Stay, out);
                }
                Action::Press => (Purpose::Press, gesture.at),
                Action::Release => return self.release(now, gesture.at, out),
                Action::Wheel { .. } | Action::Glide { .. } => {
                    match Roll::of(gesture.action).unwrap().purpose() {
                        Some(purpose) => (purpose, gesture.at),
                        None => return,
                    }
                }
                // Keys are for this page alone, if only because there is no
                // answer to trust. The others just scroll along. Enter can
                // follow a link, so that one is looked up.
                Action::Typed(_) | Action::Navigation(_)
                    if self.keys_stay
                        || self.mode == Mode::Follow
                            && !matches!(gesture.action, Action::Typed(typed)
                                if typed.submits && typed.down && !typed.local) =>
                {
                    return self.typed_alone(now, *gesture, out);
                }
                Action::Typed(typed) if typed.local => {
                    self.links[self.leader] = false;
                    out.push(self.deliver(*gesture));
                    return;
                }
                Action::Typed(typed) if self.choosing.as_ref().is_some_and(|c| c.open) => {
                    if let Some(choosing) = &mut self.choosing
                        && typed.presses
                    {
                        choosing.open = false;
                        choosing.until = now.saturating_add(CLICK_MS);
                    }
                    out.push(self.deliver(*gesture));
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
                found,
                horizontal,
                pace,
                ..
            } => {
                hops.clone_from(&found.hops);
                let mut target = found.sample.target.clone();
                pace.apply(&mut target);
                expected = Some(target);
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
            Task::Heard { gesture, .. } => (Purpose::Keyboard, gesture.at),
        };
        let ask = Ask {
            id: self.next_id(),
            since: now,
            purpose,
            hops,
            cover: None,
        };
        out.push(question(self.leader, &ask, purpose, at, expected));
        self.asking = Some((ask, task));
    }

    fn typed_alone(&mut self, now: u64, gesture: Gesture, out: &mut Out) {
        out.push(self.deliver(gesture));
        let (down, moves, writes) = match gesture.action {
            Action::Typed(typed) => (
                typed.down && !typed.local,
                typed.moves,
                typed.text || typed.submits || !typed.moves,
            ),
            _ => (true, true, false),
        };
        if !down {
            return;
        }
        self.links[self.leader] = false;
        if self.mode == Mode::Mirror && writes {
            self.everyone_missed(Reason::Focus);
        }
        if moves {
            self.scroll_page(now, gesture.at);
        }
    }

    fn everyone_missed(&mut self, reason: Reason) {
        let page = self.lanes[self.leader].place;
        for pane in self.followers() {
            self.lanes[pane].miss(page, reason);
        }
    }

    /// The user scrolls on. What was still to be lined up starts over later.
    fn stir(&mut self) {
        self.rests.clear();
        let rest = |pace: &Pace| *pace == Pace::Rest;
        self.queue
            .retain(|(_, task)| !matches!(task, Task::Measure { pace, .. } if rest(pace)));
        for lane in &mut self.lanes {
            lane.queue
                .retain(|work| !matches!(&work.job, Job::Align { pace, .. } if rest(pace)));
        }
    }

    /// Something moved the page itself. Line the others up when it is done.
    fn scroll_page(&mut self, now: u64, at: Point) {
        self.stir();
        let found = Found {
            hops: Vec::new(),
            sample: Sample::default(),
        };
        self.scroll = Some(Scroll {
            found: Arc::new(found.root(0)),
            at,
            horizontal: false,
            due: now.saturating_add(LIVE_MS),
            again: true,
            live: now.saturating_add(SWIPE_SETTLE_MS),
        });
    }

    fn drag(&mut self, now: u64, at: Point, out: &mut Out) {
        let Some(held) = &mut self.held else { return };
        held.moved |= at.x.abs_diff(held.at.x) > SLACK || at.y.abs_diff(held.at.y) > SLACK;
        let (from, touch, moved, local) = (held.at, held.touch, held.moved, held.local);
        // A slider keeps what it does to itself. Anything else is on its way
        // to another place, and nobody knows what lies there in another page.
        let away = moved && !touch && !local && !held.area.contains(at);
        held.local |= away;
        if away {
            let held = held.clone();
            self.withdraw(&held, Some(Reason::Drag), out);
        }
        let local = local || away;
        out.push(if touch {
            slide(self.leader, from, at, false, None)
        } else {
            self.deliver(Gesture {
                at,
                action: Action::Motion,
            })
        });
        if moved && !local {
            self.share(now, |_| Job::Drag(at));
        }
    }

    fn release(&mut self, now: u64, at: Point, out: &mut Out) {
        let Some(held) = self.held.take() else { return };
        out.push(if held.touch {
            slide(self.leader, held.at, at, true, None)
        } else {
            self.deliver(Gesture {
                at,
                action: Action::Release,
            })
        });
        if held.touch
            && let Some(scroll) = &mut self.scroll
        {
            scroll.again = true;
            if scroll.live > 0 {
                scroll.live = now.saturating_add(SWIPE_SETTLE_MS);
            } else {
                scroll.due = now.saturating_add(SWIPE_SETTLE_MS);
            }
        }
        if !held.touch
            && let Some(scroll) = &mut self.scroll
        {
            // That was a scrollbar.
            scroll.live = now.saturating_add(SETTLE_MS);
        } else if !held.touch && self.mode == Mode::Follow {
            // A link to another part of the page only scrolls it.
            self.scroll_page(now, at);
        }
        // Let go beside the control, and the page takes the click back.
        let away = !held.touch && !held.area.contains(at);
        if let Some((found, page)) = held.consent.clone()
            && !held.moved
            && !away
        {
            self.consented = true;
            self.press(now, page, &found, held.number, true);
        }
        if held.local {
            return;
        }
        if away {
            return self.withdraw(&held, None, out);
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
            if let Some((_, press)) = lane
                .owed
                .iter_mut()
                .find(|(_, press)| press.number == held.number)
            {
                press.clicked = true;
                continue;
            }
            lane.queue.push_back(Work {
                entered: now,
                next: now,
                page,
                answer: None,
                job: Job::Release(to),
            });
        }
    }

    fn hold(
        &mut self,
        now: u64,
        gesture: Gesture,
        found: Option<Arc<Found>>,
        others: Others,
        out: &mut Out,
    ) {
        self.presses = self.presses.wrapping_add(1);
        let number = self.presses;
        self.links.fill(false);
        self.links[self.leader] = found
            .as_ref()
            .is_some_and(|found| link(&found.sample.target));
        let page = self.lanes[self.leader].place;
        for pane in self.followers() {
            self.lanes[pane].note(page);
            if let Some(found) = &found {
                self.lanes[pane].note_frame(found);
            }
        }
        out.push(self.deliver(gesture));
        self.key = None;
        self.hover = None;
        self.scroll = None;
        self.rests.clear();
        self.held = Some(Held {
            number,
            at: gesture.at,
            area: found.as_ref().map_or(Area::WHOLE, |found| found.area()),
            moved: false,
            touch: false,
            local: others != Others::Get || self.mode == Mode::Follow,
            consent: None,
        });
        if self.mode == Mode::Follow {
            // The one click that the others get. It goes out when it is done.
            let consent = found.filter(|found| Grant::asks(&found.sample.target));
            self.held.as_mut().unwrap().consent = consent.map(|found| (found, page));
            return;
        }
        match (others, found) {
            (Others::Get, Some(found)) => {
                self.mark = Some((number, gesture.at));
                self.press(now, page, &found, number, false);
            }
            (Others::Miss(reason), _) => {
                self.mark = Some((number, gesture.at));
                self.everyone_missed(reason);
            }
            _ => {}
        }
    }

    fn press(&mut self, now: u64, page: Place, found: &Arc<Found>, number: u32, clicked: bool) {
        let wait = if Grant::asks(&found.sample.target) {
            CONSENT_MS
        } else {
            CLICK_MS
        };
        self.share_from(now, page, |_| {
            Job::Press(Press {
                found: found.clone(),
                number,
                clicked,
                until: now.saturating_add(wait),
                next: now,
                tries: 0,
                seen: None,
            })
        });
    }

    // The leading page didn't name the control. Its user still acted there.
    fn unanswered(&mut self, now: u64, task: Task, reason: Reason, out: &mut Out) {
        match task {
            Task::Point(gesture) => match gesture.action {
                Action::Motion => {}
                // Nothing of the page is there, so this is its scrollbar.
                Action::Press if reason == Reason::Layout => {
                    self.hold(now, gesture, None, Others::Stay, out);
                    self.scroll_page(now, gesture.at);
                    self.scroll.as_mut().unwrap().live = u64::MAX;
                }
                Action::Press => self.hold(now, gesture, None, Others::Miss(reason), out),
                _ => out.push(self.deliver(gesture)),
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
            Task::Measure {
                found,
                horizontal,
                only,
                pace: Pace::Rest,
                since,
            } if reason == Reason::Interrupted => {
                // Something on this page never stands still.
                let pace = if now.saturating_sub(since) < RESTLESS_MS {
                    Pace::Rest
                } else {
                    Pace::Live
                };
                let again = Task::Measure {
                    found,
                    horizontal,
                    only,
                    pace,
                    since,
                };
                self.rests.push((now.saturating_add(REST_MS), again));
            }
            Task::Measure { .. } => {}
            Task::Choice(_) => {
                if reason == Reason::Control {
                    self.choosing = None;
                }
            }
            Task::Sample(_) => self.kept = Some(reason),
            Task::Heard {
                page,
                found,
                gesture,
                ..
            } => self.heard(now, page, found, gesture, reason == Reason::Page, None),
        }
    }

    /// Pass a key on once the leading page has handled it. Text only goes to
    /// the others if it landed in the field that was asked about.
    fn heard(
        &mut self,
        now: u64,
        page: Place,
        found: Arc<Found>,
        gesture: Gesture,
        gone: bool,
        after: Option<&Found>,
    ) {
        // Space presses a button, and writes only in a field.
        let text = matches!(gesture.action, Action::Typed(typed) if typed.text)
            && found.sample.target.is(Target::ORDINARY);
        let stayed = after.is_some_and(|after| {
            let (was, is) = (&found.sample, &after.sample);
            path(&found.hops) == path(&after.hops)
                && was.page == is.page
                && was.target.keys == is.target.keys
        });
        let private = after.is_some_and(|after| {
            let target = &after.sample.target;
            target.is(Target::SECRET) || !target.is(Target::ORDINARY)
        });
        if text && (!stayed || private) || !text && after.is_none() && !gone {
            self.key = None;
            if private {
                self.kept = Some(Reason::Sensitive);
            }
            for pane in self.followers() {
                self.lanes[pane].miss(page, Reason::Focus);
            }
            return;
        }
        self.share_from(now, page, |_| Job::Type {
            found: found.clone(),
            gesture,
        });
    }

    pub fn answer(&mut self, now: u64, pane: usize, reply: Reply) -> Vec<Instruction> {
        let out = self.answered(now, pane, reply);
        self.gate(out)
    }

    fn answered(&mut self, now: u64, pane: usize, reply: Reply) -> Out {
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
        out.extend(self.ticked(now));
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
            Task::Heard {
                since,
                page,
                found: before,
                gesture,
            } => {
                let (was, is) = (&before.sample, &found.sample);
                let same = was.page == is.page && path(&before.hops) == path(&found.hops);
                if same && was.beat == is.beat && now.saturating_sub(since) < HEARD_MS {
                    // Still in the queue of a busy page. Every later answer
                    // would be about the time before it, too.
                    self.wait = now.saturating_add(8);
                    self.queue.push_front((
                        now,
                        Task::Heard {
                            since,
                            page,
                            found: before,
                            gesture,
                        },
                    ));
                } else {
                    let after = (!same || was.beat != is.beat).then(|| found.clone());
                    self.heard(now, page, before, gesture, false, after.as_deref());
                }
            }
            Task::Point(gesture) => match gesture.action {
                Action::Motion => {
                    self.lanes.iter_mut().for_each(|lane| {
                        lane.queue.retain(|work| !matches!(work.job, Job::Hover(_)))
                    });
                    self.share(now, |_| Job::Hover(found.clone()));
                }
                // Nobody repeats this one, so there is nothing to ask about.
                Action::Press if self.mode == Mode::Follow => {
                    self.hold(now, gesture, Some(found), Others::Stay, out);
                }
                // These pages can hold real sign-ins. Ask before a click on a
                // password, or on the button that would send one.
                Action::Press if target.is(Target::SECRET) || target.is(Target::GUARD) => {
                    out.extend(self.halt(self.leader, Reason::Sensitive));
                }
                // Equal rows. Another page could mean any of them. And without
                // a word about what is around it, this could be anything.
                Action::Press if target.is(Target::TWIN) || target.context.is_none() => {
                    self.hold(now, gesture, None, Others::Miss(Reason::Control), out);
                }
                Action::Press => {
                    let select = target.is(Target::SELECT);
                    self.kept = None;
                    if select && target.is(Target::ORDINARY) {
                        self.choosing = Some(Choosing {
                            found: found.clone(),
                            open: true,
                            due: now.saturating_add(CHOICE_MS),
                            until: now.saturating_add(CLICK_MS),
                        });
                    }
                    let others = if select { Others::Stay } else { Others::Get };
                    self.hold(now, gesture, Some(found), others, out);
                }
                Action::Wheel { .. } | Action::Glide { .. } => {
                    let roll = Roll::of(gesture.action).unwrap();
                    self.stir();
                    out.push(self.deliver(gesture));
                    self.scroll = Some(Scroll {
                        found: found.clone(),
                        at: gesture.at,
                        horizontal: roll.purpose() == Some(Purpose::ScrollX),
                        due: now.saturating_add(SETTLE_MS),
                        again: true,
                        live: 0,
                    });
                    for lane in &mut self.lanes {
                        lane.wheel = None;
                    }
                    self.share(now, |_| Job::Wheel {
                        found: found.clone(),
                        roll,
                    });
                }
                Action::Typed(_) | Action::Navigation(_) => {
                    self.typed(now, gesture, found, out);
                }
                Action::Release => {}
            },
            Task::Pan { at, to, horizontal } => {
                self.stir();
                self.presses = self.presses.wrapping_add(1);
                let follow = self.mode == Mode::Follow;
                out.push(self.deliver(Gesture {
                    at,
                    action: Action::Press,
                }));
                out.push(slide(self.leader, at, to, false, None));
                self.held = Some(Held {
                    number: self.presses,
                    at,
                    area: found.area(),
                    moved: true,
                    touch: true,
                    local: follow,
                    consent: None,
                });
                self.scroll = Some(Scroll {
                    found: found.clone(),
                    at,
                    horizontal,
                    due: if follow {
                        now.saturating_add(LIVE_MS)
                    } else {
                        u64::MAX
                    },
                    again: true,
                    live: if follow { u64::MAX } else { 0 },
                });
                if follow {
                    return;
                }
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
                pace,
                ..
            } => {
                // Keep the way to the region the leader scrolled.
                let mut found = Found {
                    hops: old.hops.clone(),
                    sample: found.sample.clone(),
                };
                pace.apply(&mut found.sample.target);
                let found = Arc::new(found);
                let page = self.lanes[self.leader].place;
                for pane in self.followers().filter(|&i| only.is_none_or(|n| n == i)) {
                    self.lanes[pane].queue.push_back(Work {
                        entered: now,
                        next: now,
                        page,
                        answer: None,
                        job: Job::Align {
                            found: found.clone(),
                            horizontal,
                            pace,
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
                out.push(draft(
                    self.leader,
                    Command::Inspect(Probe {
                        id,
                        at: found.sample.at,
                        purpose: Purpose::InsertSample,
                        frame: path(&found.hops),
                        reveal: false,
                        expected: Some(target.clone()),
                    }),
                ));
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
        if self.mode == Mode::Follow {
            self.links[self.leader] = link(target);
            out.push(self.deliver(gesture));
            return;
        }
        // Enter would send the form, just like its button. So would Space on
        // the button itself.
        if target.is(Target::GUARD) && (submits || presses && down && target.is(Target::ACTS)) {
            out.extend(self.halt(self.leader, Reason::Sensitive));
            return;
        }
        if down {
            self.links[self.leader] = presses && link(target);
            let page = self.lanes[self.leader].place;
            for pane in self.followers() {
                self.lanes[pane].note(page);
                self.lanes[pane].note_frame(&found);
            }
        }
        out.push(self.deliver(gesture));
        self.key = down.then(|| found.clone());
        if target.is(Target::SECRET) || target.is(Target::UNKNOWN) {
            self.kept = Some(Reason::Sensitive);
            // What is in this field now is missing everywhere else.
            if matches!(gesture.action, Action::Typed(typed) if typed.down && !typed.moves) {
                self.everyone_missed(Reason::Sensitive);
            }
            return;
        }
        // Nothing but a field that is known to be ordinary takes text. A
        // letter for the page itself can be a shortcut, and delete whatever
        // each pane happens to have selected.
        let moves = match gesture.action {
            Action::Typed(typed) => typed.moves,
            _ => true,
        };
        let presses = presses && !target.unfocused();
        if !target.is(Target::ORDINARY) && !presses && !moves {
            if down {
                self.everyone_missed(Reason::Focus);
            }
            return;
        }
        self.kept = None;
        if target.is(Target::TWIN) || target.context.is_none() && !target.unfocused() {
            self.everyone_missed(Reason::Control);
            return;
        }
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
            self.stir();
            self.scroll = Some(Scroll {
                found: Arc::new(found.root(found.hops.len())),
                at: gesture.at,
                horizontal: false,
                due: now.saturating_add(SWIPE_SETTLE_MS),
                again: true,
                live: 0,
            });
        }
        // A key that comes up only follows the one that went down.
        if down && !target.unfocused() {
            self.queue.push_front((
                now,
                Task::Heard {
                    since: now,
                    page: self.lanes[self.leader].place,
                    found,
                    gesture,
                },
            ));
            return;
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
            lane.rejoin(lead);
            let here = lane.place;
            let step = lane.step;
            // The same site isn't the same page. Nor is the next step of a
            // form at the same address, while this pane still shows the last.
            let allowed = |page: Place, exact: bool| {
                here.ready
                    && here.origin == page.origin
                    && (!exact || here.address == page.address && !Step::behind(step, here, page))
            };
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
                .position(|(page, press)| now >= press.next && allowed(*page, !press.found.roams()))
            {
                let (page, press) = lane.owed.remove(i);
                let work = Work {
                    entered: now,
                    next: now,
                    page,
                    answer: None,
                    job: Job::Press(press),
                };
                self.ask(now, pane, work, out);
                continue;
            }
            let Some(work) = lane.queue.front() else {
                return;
            };
            let consents = work.job.consents();
            let lifts = lane.grip.is_some() && matches!(work.job, Job::Release(_));
            let closed = lane.unheard == Some(here.document);
            let looks = matches!(work.job, Job::Landed(..));
            if lane.apart.is_some()
                && (!consents || closed)
                && !lifts
                && !looks
                && !work.job.drifts()
            {
                // Whatever this is for, it missed what came before it.
                let (page, own) = (work.page, here.document);
                let lasting = work.job.lasting();
                lane.queue.pop_front();
                if lasting {
                    lane.leave(page, own, Reason::Control);
                }
                continue;
            }
            // A key that never went down here doesn't come up either.
            if lane.typing.is_none()
                && matches!(&work.job, Job::Type { gesture, .. } if released(gesture.action))
            {
                lane.queue.pop_front();
                continue;
            }
            // It already went where the click leads.
            let passed = here.address != work.page.address && here.address == lead.address;
            if passed && !matches!(work.job, Job::Align { .. }) {
                let roams = matches!(&work.job, Job::Press(press) if press.found.roams());
                if !roams {
                    if matches!(work.job, Job::Release(_)) {
                        lane.grip = None;
                    }
                    lane.queue.pop_front();
                    continue;
                }
            }
            let exact = match &work.job {
                Job::Press(press) => !press.found.roams(),
                Job::Type { .. } | Job::Choose(_) | Job::Pan { .. } | Job::Sample(_) => true,
                _ => false,
            };
            // Letting go never waits. The helper knows if the page is gone.
            let free = matches!(work.job, Job::Release(_) | Job::Drag(_) | Job::Landed(..));
            let reachable = free || allowed(work.page, exact);
            if !reachable && !work.job.lasting() {
                lane.queue.pop_front();
                continue;
            }
            if !reachable && now.saturating_sub(work.entered) > PAGE_MS {
                let work = lane.queue.pop_front().unwrap();
                if consents {
                    lane.missed = Some(Reason::Page);
                } else if !free {
                    lane.miss(work.page, Reason::Page);
                }
                continue;
            }
            let mut next = 0;
            if !reachable || now < work.next {
                // The order of clicks and keys counts. Scrolling goes on.
                let ahead = lane.queue.iter().position(|work| {
                    work.job.drifts() && now >= work.next && allowed(work.page, false)
                });
                match ahead {
                    Some(i) => next = i,
                    None => return,
                }
            }
            let work = lane.queue.remove(next).unwrap();
            match work.job {
                Job::Drag(at) => {
                    if let Some(grip) = lane.grip.filter(|grip| !grip.idle) {
                        out.push(if grip.touch {
                            slide(pane, grip.start(), at, false, Some(grip.answer))
                        } else {
                            let at = grip.source.carry(at, grip.area);
                            self.pass(pane, at, Action::Motion, grip.answer)
                        });
                    }
                }
                Job::Release(at) => {
                    if let Some(grip) = lane.grip.take().filter(|grip| !grip.idle) {
                        out.push(if grip.touch {
                            slide(pane, grip.start(), at, true, Some(grip.answer))
                        } else {
                            let at = grip.source.carry(at, grip.area);
                            self.click(pane, at, Action::Release, grip.answer, grip.grant)
                        });
                        if !grip.touch {
                            self.check(now, pane, grip.answer, work.page);
                        }
                    }
                }
                Job::Wheel { roll, .. } if lane.wheel.is_some() => {
                    let (at, answer) = lane.wheel.unwrap();
                    out.push(self.pass(pane, at, roll.action(), answer));
                }
                // The key is already down in the right field. Letting it go
                // needs no second look.
                Job::Type { gesture, .. } if lane.typing.is_some() && released(gesture.action) => {
                    let answer = lane.typing.take().unwrap();
                    out.push(self.pass(pane, gesture.at, gesture.action, answer));
                }
                Job::Landed(_, ref frame) => {
                    let ask = Ask {
                        id: self.next_id(),
                        since: now,
                        purpose: Purpose::Release,
                        hops: Vec::new(),
                        cover: None,
                    };
                    let probe = Probe {
                        id: ask.id,
                        at: Point::default(),
                        purpose: Purpose::Release,
                        frame: frame.clone(),
                        reveal: false,
                        expected: None,
                    };
                    out.push(draft(pane, Command::Inspect(probe)));
                    self.lanes[pane].asking = Some((ask, work));
                }
                _ => self.ask(now, pane, work, out),
            }
        }
    }

    /// Something can slide under a press on its way. The page then holds it
    /// back, so ask, before anything that comes after it.
    fn check(&mut self, now: u64, pane: usize, answer: NonZeroU32, page: Place) {
        let lane = &mut self.lanes[pane];
        let frame = lane.pressed.clone();
        lane.queue.push_front(Work {
            entered: now,
            next: now,
            page,
            answer: None,
            job: Job::Landed(answer, frame),
        });
    }

    /// Only a press that the page held back is made once more. One that it
    /// has not heard of can still be on its way, and would then count twice.
    fn landed(&mut self, now: u64, pane: usize, work: Work, reply: Reply, out: &mut Out) {
        let Job::Landed(answer, _) = work.job else {
            return;
        };
        let lost = match reply.hit() {
            Err(Reason::Layout) => true,
            Err(Reason::Interrupted) => {
                return self.failed(now, pane, work, Reason::Interrupted, out);
            }
            _ => false,
        };
        let lane = &mut self.lanes[pane];
        let sent = lane.sent.iter().position(|(id, ..)| *id == answer);
        if let (true, Some(i)) = (lost, sent) {
            let (_, own, mut work) = lane.sent.remove(i).unwrap();
            if work.job.consents() {
                if let Job::Press(press) = &mut work.job {
                    press.clicked = true;
                }
                self.failed(now, pane, work, Reason::Layout, out);
            } else {
                lane.leave(work.page, own, Reason::Layout);
            }
        }
    }

    fn ask(&mut self, now: u64, pane: usize, work: Work, out: &mut Out) {
        let ask = Ask {
            id: self.next_id(),
            since: now,
            purpose: work.job.goal().expect("a job with a target").1,
            hops: Vec::new(),
            cover: None,
        };
        out.push(search(pane, &ask, &work.job));
        self.lanes[pane].asking = Some((ask, work));
    }

    fn matched(&mut self, now: u64, pane: usize, reply: Reply, out: &mut Out) {
        let (mut ask, mut work) = self.lanes[pane].asking.take().unwrap();
        if matches!(work.job, Job::Landed(..)) {
            return self.landed(now, pane, work, reply, out);
        }
        let answer = ask.id;
        work.answer = Some(answer);
        let depth = ask.hops.len();
        if let Some((found, control)) = ask.cover.take() {
            // The topmost thing at that point has to be the same frame.
            let Reply::Frame {
                frame,
                area,
                target,
                ..
            } = reply
            else {
                return self.failed(now, pane, work, Reason::Layout, out);
            };
            // It can also still be sliding into view.
            let hop = &found.hops[depth];
            if frame != hop.frame || !area.rests(hop.area) {
                return self.failed(now, pane, work, Reason::Layout, out);
            }
            ask.hops.push(Hop {
                frame,
                area,
                target,
            });
            if depth + 1 < found.hops.len() {
                ask.id = self.next_id();
                return self.uncover(pane, ask, work, found, control, out);
            }
            return self.act(now, pane, work, found, control, out);
        }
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
            hops: std::mem::take(&mut ask.hops),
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
            Job::Choose(_) => !have.is(Target::ORDINARY),
            Job::Type {
                found: want,
                gesture,
            } => {
                have.is(Target::SECRET)
                    || have.is(Target::UNKNOWN)
                    || want.sample.target.is(Target::ORDINARY) && !have.is(Target::ORDINARY)
                    || have.is(Target::GUARD)
                        && matches!(gesture.action, Action::Typed(typed)
                            if typed.submits || typed.presses && have.is(Target::ACTS))
            }
            _ => false,
        };
        if private {
            return self.failed(now, pane, work, Reason::Sensitive, out);
        }
        if let Job::Press(Press { found: want, .. })
        | Job::Type { found: want, .. }
        | Job::Choose(want) = &work.job
            && !want.roams()
        {
            let want = want.clone();
            if self.lanes[pane].frame_behind(&want, &found) {
                return self.failed(now, pane, work, Reason::Page, out);
            }
        }
        // A busy page can still have the last key in its queue. What has
        // focus now is then not where the next one would go.
        if matches!(work.job, Job::Type { .. })
            && self.lanes[pane].beat == Some((found.sample.page, found.sample.beat))
        {
            if now.saturating_sub(work.entered) < FIELD_MS {
                work.next = now.saturating_add(12);
                self.lanes[pane].queue.push_front(work);
            } else {
                self.lanes[pane].beat = None;
                self.failed(now, pane, work, Reason::Timeout, out);
            }
            return;
        }
        // Look twice. A dialog that still slides in would get the press where
        // another of its buttons is by then.
        if let Job::Press(press) = &mut work.job {
            let area = found.area();
            if !press.seen.is_some_and(|seen| area.rests(seen)) {
                press.seen = Some(area);
                work.next = now.saturating_add(LOOK_MS);
                return self.lanes[pane].queue.push_front(work);
            }
        }
        // Nothing outside the page or its frames may get a click that was
        // meant for a control inside one.
        let points = matches!(
            work.job,
            Job::Press(_) | Job::Pan { .. } | Job::Wheel { .. } | Job::Hover(_)
        );
        if points && found.through(0).is_none() {
            return self.failed(now, pane, work, Reason::Layout, out);
        }
        if !found.hops.is_empty() && matches!(work.job, Job::Press(_) | Job::Pan { .. }) {
            let next = Ask {
                id: self.next_id(),
                since: now,
                purpose: Purpose::Cover,
                hops: Vec::new(),
                cover: None,
            };
            return self.uncover(pane, next, work, found, answer, out);
        }
        self.act(now, pane, work, found, answer, out);
    }

    /// Ask the next document on the way down what it shows at the point.
    fn uncover(
        &mut self,
        pane: usize,
        mut ask: Ask,
        work: Work,
        found: Found,
        control: NonZeroU32,
        out: &mut Out,
    ) {
        let at = found.through(ask.hops.len()).unwrap_or_default();
        out.push(question(pane, &ask, Purpose::Cover, at, None));
        ask.cover = Some((found, control));
        self.lanes[pane].asking = Some((ask, work));
    }

    fn act(
        &mut self,
        now: u64,
        pane: usize,
        mut work: Work,
        found: Found,
        answer: NonZeroU32,
        out: &mut Out,
    ) {
        let at = found.through(0).unwrap_or_default();
        let record = work.clone();
        match &mut work.job {
            Job::Hover(_) => out.push(self.pass(pane, at, Action::Motion, answer)),
            Job::Press(press) => {
                let (want, have) = (&press.found.sample.target, &found.sample.target);
                // This pane may already show the result of the click.
                let idle = want.state != [0; 2] && have.state != [0; 2] && want.state != have.state;
                self.links[pane] = !idle && link(&found.sample.target);
                self.lanes[pane].pressed = path(&found.hops);
                let grant = Grant::new(want, have);
                if !idle {
                    self.sent(pane, answer, &record);
                    out.push(self.click(pane, at, Action::Press, answer, grant));
                }
                if press.clicked {
                    if !idle {
                        out.push(self.click(pane, at, Action::Release, answer, grant));
                        self.check(now, pane, answer, record.page);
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
                    let pressed = press.found.through(0).unwrap_or_default();
                    let moved = source.carry(pressed, area);
                    area.0[0] += i32::from(at.x) - i32::from(moved.x);
                    area.0[1] += i32::from(at.y) - i32::from(moved.y);
                    self.lanes[pane].grip = Some(Grip {
                        answer,
                        area,
                        source,
                        number: press.number,
                        grant,
                        idle,
                        touch: false,
                    });
                }
                self.joined(pane);
            }
            Job::Wheel { roll, .. } => {
                let action = roll.action();
                self.lanes[pane].wheel = Some((at, answer));
                out.push(self.pass(pane, at, action, answer));
            }
            Job::Type {
                found: want,
                gesture,
            } => {
                let (want, have) = (want.sample.target.state, found.sample.target.state);
                let toggles = matches!(gesture.action, Action::Typed(typed) if typed.presses);
                let idle = toggles && want != [0; 2] && have != [0; 2] && want != have;
                let down = !idle && !released(gesture.action);
                if down {
                    self.links[pane] = toggles && link(&found.sample.target);
                }
                if !idle {
                    self.sent(pane, answer, &record);
                    out.push(self.pass(pane, at, gesture.action, answer));
                }
                let lane = &mut self.lanes[pane];
                lane.typing = down.then_some(answer);
                // Loose keys for the page itself leave no trace to wait for.
                lane.beat = (down && !found.sample.target.unfocused())
                    .then_some((found.sample.page, found.sample.beat));
                self.joined(pane);
            }
            Job::Pan {
                from, to, release, ..
            } => {
                self.sent(pane, answer, &record);
                out.push(self.pass(pane, at, Action::Press, answer));
                let grip = Grip {
                    answer,
                    area: found.area(),
                    source: Area([from.x.into(), from.y.into(), 0, 0]),
                    number: 0,
                    grant: None,
                    idle: false,
                    touch: true,
                };
                out.push(slide(pane, *from, *to, *release, Some(answer)));
                if !*release {
                    self.lanes[pane].grip = Some(grip);
                }
            }
            Job::Choose(_) => self.joined(pane),
            Job::Align { .. } => {}
            Job::Sample(_) => {
                let id = self.next_id();
                out.push(draft(
                    pane,
                    Command::Inspect(Probe {
                        id,
                        at: found.sample.at,
                        purpose: Purpose::InsertSample,
                        frame: path(&found.hops),
                        reveal: false,
                        expected: Some(found.sample.target.clone()),
                    }),
                ));
                self.joined(pane);
            }
            Job::Drag(_) | Job::Release(_) | Job::Landed(..) => {}
        }
    }

    fn joined(&mut self, pane: usize) {
        self.lanes[pane].missed = None;
    }

    fn failed(&mut self, now: u64, pane: usize, mut work: Work, reason: Reason, out: &mut Out) {
        let lane = &mut self.lanes[pane];
        if work.job.lasting() {
            lane.note(work.page);
        }
        let page = work.page;
        let consents = work.job.consents();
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
                        return lane.miss(page, reason);
                    }
                }
                press.seen = None;
                let target = &press.found.sample.target;
                // Text and empty space have nothing that can still turn up.
                let waits = target.is(Target::LABELLED)
                    && !target.is(Target::STILL)
                    && reason != Reason::Sensitive
                    && now < press.until;
                if !waits {
                    if consents {
                        lane.missed = Some(reason);
                    } else {
                        lane.miss(page, reason);
                    }
                    return;
                }
                press.next = now.saturating_add(RETRY_MS);
                press.tries += 1;
                if consents {
                    if lane.owed.len() >= 4 {
                        lane.owed.remove(0);
                    }
                    lane.owed.push((page, press.clone()));
                } else {
                    // Everything after it waits for it.
                    work.next = press.next;
                    lane.queue.push_front(work);
                }
            }
            Job::Type { .. } => {
                lane.typing = None;
                let waits =
                    reason != Reason::Sensitive && now.saturating_sub(work.entered) < FIELD_MS;
                if waits {
                    work.next = now.saturating_add(RETRY_MS / 2);
                    lane.queue.push_front(work);
                } else {
                    lane.miss(page, reason);
                }
            }
            Job::Choose(_) => {
                if now.saturating_sub(work.entered) < FIELD_MS {
                    work.next = now.saturating_add(RETRY_MS);
                    lane.queue.push_front(work);
                } else {
                    lane.miss(page, reason);
                }
            }
            Job::Wheel { found, roll } => {
                // No such list here. Let the page under the same point take
                // it. The correction afterwards lines up what it can. Another
                // site gets nothing.
                if matches!(reason, Reason::Control | Reason::Layout)
                    && let (Some(at), Some(answer)) = (found.through(0), work.answer)
                {
                    lane.wheel = Some((at, answer));
                    let action = roll.action();
                    out.push(self.pass(pane, at, action, answer));
                }
            }
            Job::Sample(_) => lane.miss(page, reason),
            Job::Align {
                found,
                horizontal,
                pace: Pace::Rest,
            } if reason == Reason::Interrupted => {
                let mut pace = Pace::Rest;
                let mut found = found.clone();
                if now.saturating_sub(work.entered) >= RESTLESS_MS {
                    pace = Pace::Live;
                    pace.apply(&mut Arc::make_mut(&mut found).sample.target);
                }
                let horizontal = *horizontal;
                work.job = Job::Align {
                    found,
                    horizontal,
                    pace,
                };
                work.next = now.saturating_add(REST_MS);
                lane.queue.push_front(work);
            }
            Job::Hover(_)
            | Job::Align { .. }
            | Job::Pan { .. }
            | Job::Drag(_)
            | Job::Release(_) => {}
            // The page is busy, or hangs. Nobody knows what it makes of that
            // press, so wait, and then leave this page alone.
            Job::Landed(answer, _) => {
                let answer = *answer;
                let Some(i) = lane.sent.iter().position(|(id, ..)| *id == answer) else {
                    return;
                };
                let wait = if lane.sent[i].2.job.consents() {
                    CONSENT_MS
                } else {
                    LAND_MS
                };
                if now.saturating_sub(work.entered) < wait {
                    work.next = now.saturating_add(LOOK_MS / 2);
                    return lane.queue.push_front(work);
                }
                let (_, own, sent) = lane.sent.remove(i).unwrap();
                lane.unheard = Some(own);
                lane.owed.clear();
                lane.leave(sent.page, own, Reason::Timeout);
            }
        }
    }
}

fn draft(pane: usize, command: Command) -> Draft {
    Draft {
        pane,
        command,
        answer: None,
        grant: None,
    }
}

/// Leads to an address of its own, and isn't the button of a form.
fn link(target: &Target) -> bool {
    target.keys[5] != [0; 2] && !target.is(Target::ACTS)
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
) -> Draft {
    draft(
        pane,
        Command::Inspect(Probe {
            id: ask.id,
            at,
            purpose,
            frame: path(&ask.hops),
            reveal: false,
            expected,
        }),
    )
}

/// The next step towards a control in a follower. Go through its copy of
/// each frame first.
fn search(pane: usize, ask: &Ask, job: &Job) -> Draft {
    let (found, purpose) = job.goal().expect("a job with a target");
    let reveal = matches!(job, Job::Press(_) | Job::Type { .. });
    let (purpose, mut target) = match found.hops.get(ask.hops.len()) {
        Some(hop) => (Purpose::Frame, hop.target.clone()),
        None => (purpose, found.sample.target.clone()),
    };
    // A cookie dialog lies over any page. What is around its frame differs.
    if purpose == Purpose::Frame && found.roams() {
        target.context = None;
    }
    draft(
        pane,
        Command::Inspect(Probe {
            id: ask.id,
            at: target.spot,
            purpose,
            frame: path(&ask.hops),
            reveal,
            expected: Some(target),
        }),
    )
}

fn slide(pane: usize, from: Point, to: Point, release: bool, answer: Option<NonZeroU32>) -> Draft {
    Draft {
        answer,
        ..draft(pane, Command::Slide { from, to, release })
    }
}
