//! Local-only mobile input. No Session handle, shared edits, credentials
//! or renderer handles cross this boundary.
mod pixels;
pub use pixels::{FrameBand, PixelCounts, compare_pixels};

use mellow_compare::{Action, Command, Gesture, Instruction, Key, Point, Reason, Replay, Reply};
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
        }
    }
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
    pub ticket: u32,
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
}

#[derive(uniffi::Object)]
pub struct ComparisonInput {
    start: Instant,
    replay: Mutex<Replay>,
}

impl ComparisonInput {
    fn update(&self, f: impl FnOnce(&mut Replay, u64) -> Vec<Instruction>) -> ComparisonBatch {
        let mut replay = self.replay.lock().unwrap();
        let instructions = f(&mut replay, self.start.elapsed().as_millis() as u64);
        ComparisonBatch {
            leader: replay.leader() as i32,
            problem: replay.stopped().map(|s| s.pane as i32),
            reason: replay.stopped().map(|s| s.reason.into()),
            mismatch_point: replay.mismatch_point().map(|at| ComparisonPoint {
                x: f64::from(at.x) / f64::from(u16::MAX),
                y: f64::from(at.y) / f64::from(u16::MAX),
            }),
            steps: instructions.into_iter().map(Into::into).collect(),
        }
    }
}

#[uniffi::export]
impl ComparisonInput {
    #[uniffi::constructor]
    pub fn new(gecko_leads: bool) -> Self {
        Self {
            start: Instant::now(),
            replay: Mutex::new(Replay::new(2, gecko_leads as usize).unwrap()),
        }
    }

    pub fn settled(&self) -> bool {
        self.replay.lock().unwrap().settled()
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
            |replay, now| match (Point::from_ratio(x, y), action.action(dx, dy)) {
                (Some(at), Some(action)) => {
                    replay.input(now, pane as usize, Gesture { at, action })
                }
                _ => replay.stop(pane as usize, Reason::Interrupted),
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
            |replay, now| match (Point::from_ratio(x, y), Point::from_ratio(to_x, to_y)) {
                (Some(from), Some(to)) => {
                    replay.begin_swipe(now, pane as usize, from, to, horizontal)
                }
                _ => replay.stop(pane as usize, Reason::Layout),
            },
        )
    }

    pub fn sample_text(&self, pane: i32, x: f64, y: f64) -> ComparisonBatch {
        self.update(|replay, now| match Point::from_ratio(x, y) {
            Some(at) => replay.sample_text(now, pane as usize, at),
            None => replay.stop(pane as usize, Reason::Layout),
        })
    }
    pub fn answer(&self, pane: i32, json: String) -> ComparisonBatch {
        self.update(|replay, now| match Reply::parse(&json) {
            Some(r) => replay.answer(now, pane as usize, r),
            // Not an answer to anything. The question runs out by itself.
            None => Vec::new(),
        })
    }
    pub fn tick(&self) -> ComparisonBatch {
        self.update(Replay::tick)
    }

    pub fn pause(&self) -> ComparisonBatch {
        self.update(|replay, _| {
            let stop = replay.stop(replay.leader(), Reason::Paused);
            replay.separate();
            stop
        })
    }

    pub fn resume(&self, pane: i32) -> ComparisonBatch {
        self.update(|replay, _| {
            let stop = replay.stop(replay.leader(), Reason::Paused);
            replay.resume(pane as usize);
            stop
        })
    }

    pub fn invalidate(&self, pane: i32, layout: bool) -> ComparisonBatch {
        self.update(|replay, _| {
            replay.invalidate(
                pane as usize,
                if layout { Reason::Layout } else { Reason::Page },
            )
        })
    }

    pub fn interrupt(&self, pane: i32, reason: ComparisonPause) -> ComparisonBatch {
        self.update(|replay, _| {
            let reason = match reason {
                ComparisonPause::Page => Reason::Page,
                ComparisonPause::Focus => Reason::Focus,
                ComparisonPause::Layout => Reason::Layout,
                ComparisonPause::Sensitive => Reason::Sensitive,
                ComparisonPause::Prompt => Reason::Prompt,
                ComparisonPause::Control => Reason::Control,
                ComparisonPause::Timeout => Reason::Timeout,
                _ => Reason::Interrupted,
            };
            replay.stop(pane as usize, reason)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_compare::{Area, Probe, Sample, Target};
    fn answer(s: &ComparisonStep) -> String {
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
                    flags: Target::LABELLED,
                    ..Target::default()
                },
            }),
        }
        .json()
    }

    #[test]
    fn the_leading_pane_acts_first_and_the_other_at_its_own_point() {
        let input = ComparisonInput::new(true);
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
        let input = ComparisonInput::new(true);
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
