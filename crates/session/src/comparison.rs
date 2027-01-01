//! Local-only mobile input. No Session handle, shared edits, credentials
//! or renderer handles cross this boundary.
mod pixels;
pub use pixels::{FrameBand, PixelCounts, compare_pixels};

use mellow_compare::{
    Action, Command, Course, Follow, Gesture, Instruction, Key, Link, Mode, Place, Point, Reason,
    Replay, Reply, Typed,
};
use std::num::NonZeroU32;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum ComparisonAction {
    Inspect,
    Cancel,
    Move,
    Press,
    Release,
    Wheel,
    Tab,
    BackTab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PanMove,
    PanEnd,
    /// Send the keystroke or text that the ticket stands for.
    Type,
}

impl ComparisonAction {
    fn action(self, dx: i16, dy: i16) -> Option<Action> {
        Some(match self {
            Self::Move => Action::Motion,
            Self::Press => Action::Press,
            Self::Release => Action::Release,
            Self::Wheel if dx != 0 || dy != 0 => Action::Wheel { dx, dy },
            Self::Tab => Action::Navigation(Key::Tab),
            Self::BackTab => Action::Navigation(Key::BackTab),
            Self::Left => Action::Navigation(Key::Left),
            Self::Right => Action::Navigation(Key::Right),
            Self::Up => Action::Navigation(Key::Up),
            Self::Down => Action::Navigation(Key::Down),
            Self::Home => Action::Navigation(Key::Home),
            Self::End => Action::Navigation(Key::End),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum ComparisonPause {
    Page,
    Focus,
    Layout,
    Control,
    Sensitive,
    Prompt,
    Interrupted,
    Timeout,
    Paused,
}
impl From<Reason> for ComparisonPause {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::Page => Self::Page,
            Reason::Focus => Self::Focus,
            Reason::Layout => Self::Layout,
            Reason::Control => Self::Control,
            Reason::Sensitive => Self::Sensitive,
            Reason::Prompt => Self::Prompt,
            Reason::Interrupted => Self::Interrupted,
            Reason::Timeout => Self::Timeout,
            Reason::Paused => Self::Paused,
            Reason::Drag => Self::Control,
        }
    }
}

/// What a key can do, without which key it is.
#[derive(Clone, Copy, Debug, uniffi::Record)]
pub struct ComparisonKey {
    pub ticket: u32,
    /// Enter, which can send a form.
    pub submits: bool,
    /// Enter or Space, which can press a button.
    pub presses: bool,
    pub down: bool,
    /// Writes something.
    pub text: bool,
    /// Scrolls, moves focus or closes something. Nothing else may go to a
    /// page where no field has focus.
    pub moves: bool,
}

#[derive(Clone, uniffi::Record)]
pub struct ComparisonStep {
    pub pane: i32,
    pub action: ComparisonAction,
    pub x: f64,
    pub y: f64,
    pub dx: i16,
    pub dy: i16,
    pub question: Option<String>,
    #[uniffi(default = 0)]
    pub ticket: u32,
    /// The answer this input follows from. Zero in the leading pane. Give it
    /// back to [`ComparisonInput::dropped`] if its page is gone by then.
    #[uniffi(default = 0)]
    pub answer: u32,
}

impl From<Instruction> for ComparisonStep {
    fn from(item: Instruction) -> Self {
        use ComparisonAction as C;
        let mut step = Self {
            pane: item.pane as i32,
            action: C::Cancel,
            x: 0.,
            y: 0.,
            dx: 0,
            dy: 0,
            question: None,
            ticket: 0,
            answer: item.answer.map_or(0, |answer| answer.get()),
        };
        match item.command {
            Command::Inspect(q) => {
                step.action = C::Inspect;
                step.question = Some(q.json());
            }
            Command::Cancel => {}
            Command::Slide { from, to, release } => {
                step.action = if release { C::PanEnd } else { C::PanMove };
                step.x = (f64::from(to.x) - f64::from(from.x)) / f64::from(u16::MAX);
                step.y = (f64::from(to.y) - f64::from(from.y)) / f64::from(u16::MAX);
            }
            Command::Deliver(g) => {
                step.x = g.at.x as f64 / u16::MAX as f64;
                step.y = g.at.y as f64 / u16::MAX as f64;
                step.action = match g.action {
                    Action::Motion => C::Move,
                    Action::Press => C::Press,
                    Action::Release => C::Release,
                    Action::Wheel { dx, dy } => {
                        step.dx = dx;
                        step.dy = dy;
                        C::Wheel
                    }
                    Action::Typed(typed) => {
                        step.ticket = typed.ticket;
                        C::Type
                    }
                    Action::Navigation(key) => match key {
                        Key::Tab => C::Tab,
                        Key::BackTab => C::BackTab,
                        Key::Left => C::Left,
                        Key::Right => C::Right,
                        Key::Up => C::Up,
                        Key::Down => C::Down,
                        Key::Home => C::Home,
                        Key::End => C::End,
                    },
                }
            }
        }
        step
    }
}

/// Load this address in the pane with a plain GET.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ComparisonVisit {
    pub pane: i32,
    pub url: String,
}

/// Where a pane stands next to the one that leads.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum ComparisonStanding {
    Following,
    Waiting,
    Elsewhere,
    Missed,
}

#[derive(Clone, uniffi::Record)]
pub struct ComparisonPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, uniffi::Record)]
pub struct ComparisonBatch {
    pub leader: i32,
    pub problem: Option<i32>,
    pub reason: Option<ComparisonPause>,
    pub mismatch_point: Option<ComparisonPoint>,
    pub steps: Vec<ComparisonStep>,
    pub visits: Vec<ComparisonVisit>,
    pub standings: Vec<ComparisonStanding>,
    /// What was typed stayed in the leading pane.
    pub kept_private: bool,
}

struct Pair {
    replay: Replay,
    follow: Follow,
    ready: [bool; 2],
}

impl Pair {
    fn standing(&self, pane: usize) -> ComparisonStanding {
        use ComparisonStanding as S;
        if pane == self.replay.leader() {
            return S::Following;
        }
        match (self.follow.course(pane), self.replay.link(pane)) {
            (Course::Elsewhere, _) => S::Elsewhere,
            (Course::Underway, _) | (_, Link::Waiting) => S::Waiting,
            (_, Link::Diverged(_) | Link::LeftOut(_)) => S::Missed,
            (Course::Same, Link::Linked) => S::Following,
        }
    }
}

#[derive(uniffi::Object)]
pub struct ComparisonInput {
    start: Instant,
    pair: Mutex<Pair>,
}

impl ComparisonInput {
    fn update(&self, f: impl FnOnce(&mut Pair, u64) -> Vec<Instruction>) -> ComparisonBatch {
        let mut pair = self.pair.lock().unwrap();
        let now = self.start.elapsed().as_millis() as u64;
        for pane in 0..2 {
            let place = Place {
                origin: pair.follow.origin(pane),
                address: pair.follow.place(pane),
                document: pair.follow.document(pane),
                ready: pair.ready[pane],
            };
            pair.replay.place(pane, place);
        }
        let instructions = f(&mut pair, now);
        let linked = pair.replay.stopped().is_none();
        let visits = if linked {
            pair.follow.tick(now)
        } else {
            Vec::new()
        };
        let replay = &pair.replay;
        ComparisonBatch {
            leader: replay.leader() as i32,
            problem: replay.stopped().map(|s| s.pane as i32),
            reason: replay.stopped().map(|s| s.reason.into()),
            mismatch_point: replay.mismatch_point().map(|at| ComparisonPoint {
                x: f64::from(at.x) / f64::from(u16::MAX),
                y: f64::from(at.y) / f64::from(u16::MAX),
            }),
            steps: instructions.into_iter().map(Into::into).collect(),
            visits: visits
                .into_iter()
                .map(|visit| ComparisonVisit {
                    pane: visit.pane as i32,
                    url: visit.url,
                })
                .collect(),
            standings: (0..2).map(|pane| pair.standing(pane)).collect(),
            kept_private: linked && replay.kept_private(),
        }
    }
}

fn index(pane: i32) -> usize {
    usize::try_from(pane).unwrap_or(usize::MAX)
}

#[uniffi::export]
impl ComparisonInput {
    #[uniffi::constructor]
    pub fn new(gecko_leads: bool) -> Self {
        let leader = gecko_leads as usize;
        // Nobody can choose yet, so keep what there was.
        let mut replay = Replay::new(2, leader).unwrap();
        replay.set_mode(Mode::Mirror);
        let mut follow = Follow::new(2, leader);
        follow.set_mode(Mode::Mirror);
        Self {
            start: Instant::now(),
            pair: Mutex::new(Pair {
                replay,
                follow,
                ready: [false; 2],
            }),
        }
    }

    /// A page reported its address. Only a plain GET can load it elsewhere.
    pub fn address(
        &self,
        pane: i32,
        url: String,
        get: bool,
        same_document: bool,
    ) -> ComparisonBatch {
        self.update(|pair, now| {
            pair.follow
                .address(now, index(pane), &url, get, same_document);
            if same_document {
                Vec::new()
            } else {
                pair.replay.invalidate(index(pane), Reason::Page)
            }
        })
    }

    /// The page at the last address turned out to be a plain GET.
    pub fn proven(&self, pane: i32) -> ComparisonBatch {
        self.update(|pair, now| {
            pair.follow.proven(now, index(pane));
            Vec::new()
        })
    }

    /// The user did something in the leading pane that isn't a gesture,
    /// such as Back or a word from the on-screen keyboard.
    pub fn acted(&self) {
        let now = self.start.elapsed().as_millis() as u64;
        self.pair.lock().unwrap().follow.acted(now);
    }

    pub fn loading(&self, pane: i32, running: bool) -> ComparisonBatch {
        self.update(|pair, _| {
            pair.follow.loading(index(pane), running);
            Vec::new()
        })
    }

    /// The pane shows its page and can take input.
    pub fn usable(&self, pane: i32, ready: bool) -> ComparisonBatch {
        self.update(|pair, _| {
            if let Some(slot) = pair.ready.get_mut(index(pane)) {
                *slot = ready;
            }
            Vec::new()
        })
    }

    /// A new page replaces this one. Forget where it was.
    pub fn reopen(&self, pane: i32) -> ComparisonBatch {
        self.update(|pair, _| {
            if let Some(slot) = pair.ready.get_mut(index(pane)) {
                *slot = false;
                pair.follow.reset(index(pane));
            }
            pair.replay.invalidate(index(pane), Reason::Page)
        })
    }

    /// Input for another pane was held back. Its page is no longer there.
    pub fn dropped(&self, pane: i32, answer: u32) -> ComparisonBatch {
        self.update(|pair, now| match NonZeroU32::new(answer) {
            Some(answer) => pair.replay.dropped(now, index(pane), answer),
            None => Vec::new(),
        })
    }

    /// True once after the user pressed a link in this pane. Only then may a
    /// page open the address that it wants in a new window.
    pub fn followed_link(&self, pane: i32) -> bool {
        self.pair.lock().unwrap().replay.followed_link(index(pane))
    }

    /// Where a replacement can join. Never the result of a form.
    pub fn joining(&self) -> Option<String> {
        let pair = self.pair.lock().unwrap();
        pair.follow.joining()
    }

    /// Put a pane that rejoined at the same place on the page.
    pub fn realign(&self, pane: i32) -> ComparisonBatch {
        self.update(|pair, now| pair.replay.realign(now, index(pane)))
    }

    /// A key from a hardware keyboard. The app holds the event itself.
    pub fn typed(&self, pane: i32, key: ComparisonKey) -> ComparisonBatch {
        self.update(|pair, now| {
            pair.follow.acted(now);
            let gesture = Gesture {
                at: Point::default(),
                action: Action::Typed(Typed {
                    ticket: key.ticket,
                    submits: key.submits,
                    presses: key.presses,
                    down: key.down,
                    text: key.text,
                    moves: key.moves,
                    local: false,
                }),
            };
            pair.replay.input(now, index(pane), gesture)
        })
    }

    pub fn settled(&self) -> bool {
        self.pair.lock().unwrap().replay.settled()
    }

    /// The leading pane is still busy with the last action.
    pub fn leading(&self) -> bool {
        self.pair.lock().unwrap().replay.leading()
    }

    /// No pane has anything left to do, so the clock can stop.
    pub fn resting(&self) -> bool {
        let pair = self.pair.lock().unwrap();
        pair.replay.stopped().is_some() || pair.replay.settled() && pair.follow.settled()
    }

    pub fn gesture(
        &self,
        pane: i32,
        action: ComparisonAction,
        x: f64,
        y: f64,
        dx: i16,
        dy: i16,
    ) -> ComparisonBatch {
        self.update(
            |pair, now| match (Point::from_ratio(x, y), action.action(dx, dy)) {
                (Some(at), Some(action)) => {
                    if action == Action::Release {
                        pair.follow.acted(now);
                    }
                    pair.replay.input(now, index(pane), Gesture { at, action })
                }
                _ => Vec::new(),
            },
        )
    }
    pub fn begin_swipe(
        &self,
        pane: i32,
        x: f64,
        y: f64,
        to_x: f64,
        to_y: f64,
        horizontal: bool,
    ) -> ComparisonBatch {
        self.update(
            |pair, now| match (Point::from_ratio(x, y), Point::from_ratio(to_x, to_y)) {
                (Some(from), Some(to)) => {
                    pair.replay
                        .begin_swipe(now, index(pane), from, to, horizontal)
                }
                _ => Vec::new(),
            },
        )
    }

    pub fn sample_text(&self, pane: i32, x: f64, y: f64) -> ComparisonBatch {
        self.update(|pair, now| match Point::from_ratio(x, y) {
            Some(at) => pair.replay.sample_text(now, index(pane), at),
            None => Vec::new(),
        })
    }
    pub fn answer(&self, pane: i32, json: String) -> ComparisonBatch {
        self.update(|pair, now| match Reply::parse(&json) {
            Some(r) => pair.replay.answer(now, index(pane), r),
            // Not an answer to anything. The question runs out by itself.
            None => Vec::new(),
        })
    }
    pub fn tick(&self) -> ComparisonBatch {
        self.update(|pair, now| pair.replay.tick(now))
    }

    pub fn pause(&self) -> ComparisonBatch {
        self.update(|pair, _| {
            let stop = pair.replay.stop(pair.replay.leader(), Reason::Paused);
            pair.replay.separate();
            stop
        })
    }

    pub fn resume(&self, pane: i32) -> ComparisonBatch {
        self.update(|pair, _| {
            let stop = pair.replay.stop(pair.replay.leader(), Reason::Paused);
            if pair.replay.resume(index(pane)) {
                pair.follow.lead(index(pane));
            }
            stop
        })
    }

    pub fn invalidate(&self, pane: i32, layout: bool) -> ComparisonBatch {
        self.update(|pair, _| {
            pair.replay.invalidate(
                index(pane),
                if layout { Reason::Layout } else { Reason::Page },
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_compare::{Area, Probe, Sample, Target};
    fn key(ticket: u32) -> ComparisonKey {
        ComparisonKey {
            ticket,
            submits: false,
            presses: false,
            down: true,
            text: true,
            moves: false,
        }
    }
    fn answer(s: &ComparisonStep) -> String {
        heard(s, 0)
    }

    /// `beat` counts the keys the page has handled by then.
    fn heard(s: &ComparisonStep, beat: u32) -> String {
        let q = Probe::parse(s.question.as_deref().unwrap()).unwrap();
        let point = Point::from_ratio(0.8, 0.3).unwrap();
        let at = if q.expected.is_some() { point } else { q.at };
        Reply::Hit {
            id: q.id,
            result: Ok(Sample {
                at,
                area: Area::WHOLE,
                target: Target {
                    origin: [1, 2],
                    keys: [[5, 6]; 7],
                    within: point,
                    flags: Target::LABELLED | Target::ORDINARY,
                    context: Some(mellow_compare::Context::default()),
                    ..Target::default()
                },
                page: [1, s.pane as u32],
                beat,
            }),
        }
        .json()
    }

    fn pair() -> ComparisonInput {
        let input = ComparisonInput::new(true);
        for pane in 0..2 {
            input.address(pane, "https://site.test/".into(), true, false);
            input.usable(pane, true);
        }
        input
    }

    #[test]
    fn a_pane_that_stays_behind_is_sent_once_by_address_only() {
        let input = pair();
        assert_eq!(input.tick().standings, [ComparisonStanding::Following; 2]);
        input.address(1, "https://site.test/next".into(), true, false);
        assert_eq!(input.tick().standings[0], ComparisonStanding::Waiting);
        std::thread::sleep(std::time::Duration::from_millis(1250));
        assert_eq!(
            input.tick().visits,
            [ComparisonVisit {
                pane: 0,
                url: "https://site.test/next".into()
            }]
        );
        assert!(input.tick().visits.is_empty());
        input.address(1, "https://site.test/receipt".into(), false, false);
        assert_eq!(input.joining(), None);
        assert_eq!(input.tick().standings[0], ComparisonStanding::Elsewhere);
    }

    #[test]
    fn a_page_proven_to_be_a_get_later_still_brings_the_other_pane() {
        let input = pair();
        std::thread::sleep(std::time::Duration::from_millis(1250));
        input.tick();
        assert!(input.resting());
        input.address(1, "https://site.test/next".into(), false, false);
        assert!(!input.resting());
        std::thread::sleep(std::time::Duration::from_millis(1250));
        assert!(input.tick().visits.is_empty());
        input.proven(1);
        std::thread::sleep(std::time::Duration::from_millis(1250));
        assert_eq!(input.tick().visits.len(), 1);
        assert!(input.resting());
    }

    #[test]
    fn a_key_waits_for_the_leading_field_and_a_password_keeps_it() {
        let input = pair();
        let asked = input.typed(1, key(7));
        let sent = input.answer(1, answer(&asked.steps[0]));
        assert_eq!(
            (sent.steps[0].action, sent.steps[0].ticket),
            (ComparisonAction::Type, 7)
        );
        // The leading page is asked again, now that it had the key.
        let shared = input.answer(1, heard(&sent.steps[1], 1));
        let other = input.answer(0, answer(&shared.steps[0]));
        let step = &other.steps[0];
        assert_eq!((step.pane, step.ticket), (0, 7));
        assert_ne!(step.answer, 0);
        assert!(input.dropped(0, step.answer).steps.is_empty());
        assert_eq!(input.tick().standings[0], ComparisonStanding::Missed);
        let asked = input.typed(1, key(8));
        let secret = answer(&asked.steps[0]).replace("\"flags\":272", "\"flags\":17");
        let kept = input.answer(1, secret);
        assert_eq!(kept.steps.len(), 1);
        assert!(kept.kept_private);
    }

    #[test]
    fn the_leading_pane_acts_first_and_the_other_at_its_own_point() {
        let input = pair();
        let source = input.gesture(1, ComparisonAction::Press, 0.4, 0.6, 0, 0);
        assert_eq!(source.steps[0].pane, 1);
        let reply = answer(&source.steps[0]);
        assert!(input.answer(0, reply.clone()).steps.is_empty());
        let acted = input.answer(1, reply);
        assert_eq!(acted.steps.len(), 2);
        assert_eq!(
            (acted.steps[0].pane, acted.steps[0].action),
            (1, ComparisonAction::Press)
        );
        assert!((acted.steps[0].x - 0.4).abs() < 0.0001);
        let followed = input.answer(0, answer(&acted.steps[1]));
        assert_eq!(followed.steps.len(), 1);
        assert!((followed.steps[0].x - 0.8).abs() < 0.0001);
        let stopped = input.pause();
        assert_eq!(stopped.reason, Some(ComparisonPause::Paused));
        assert!(
            stopped
                .steps
                .iter()
                .all(|s| s.action == ComparisonAction::Cancel)
        );
        assert_eq!(stopped.steps.len(), 2);
        assert_eq!(input.resume(0).leader, 0);
    }

    #[test]
    fn a_miss_is_marked_where_the_user_acted_until_the_view_changes() {
        let input = pair();
        let source = input.gesture(1, ComparisonAction::Press, 0.4, 0.6, 0, 0);
        let asked = input.answer(1, answer(&source.steps[0]));
        let q = Probe::parse(asked.steps[1].question.as_ref().unwrap()).unwrap();
        let missed = input.answer(0, Reply::stopped(q.id, Reason::Control).json());
        // The pair stays linked. Only the other pane is behind.
        assert_eq!(missed.reason, None);
        let mark = missed.mismatch_point.unwrap();
        assert!((mark.x - 0.4).abs() < 0.0001 && (mark.y - 0.6).abs() < 0.0001);
        assert!(input.invalidate(1, true).mismatch_point.is_none());
    }

    #[test]
    fn native_messages_cannot_inject_commands() {
        let input = ComparisonInput::new(false);
        for invalid in ["{}", r#"{"id":2,"result":{"Ok":{"action":"Release"}}}"#] {
            let reply = input.answer(0, invalid.into());
            assert!(reply.steps.is_empty() && reply.reason.is_none());
        }
        let wrong = input.gesture(0, ComparisonAction::Inspect, 0.5, 0.5, 0, 0);
        assert!(wrong.steps.is_empty());
    }
}
