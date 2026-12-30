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
            None => replay.stop(pane as usize, Reason::Interrupted),
        })
    }
    pub fn align(&self, pane: i32, x: f64, y: f64, horizontal: bool) -> ComparisonBatch {
        self.update(|replay, now| {
            Point::from_ratio(x, y).map_or_else(Vec::new, |at| {
                replay.after_swipe(now, pane as usize, at, horizontal)
            })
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
    use mellow_compare::{Probe, Sample, Target};
    fn answer(s: &ComparisonStep) -> String {
        let q = Probe::parse(s.question.as_deref().unwrap()).unwrap();
        let point = Point::from_ratio(0.8, 0.3).unwrap();
        let at = if q.expected.is_some() { point } else { q.at };
        Reply::Hit {
            id: q.id,
            result: Ok(Sample {
                at,
                target: Target {
                    page: [1, 2],
                    focus: [3, 4],
                    node: [5, 6],
                    within: point,
                    offset: 0,
                    anchor: None,
                    outer: None,
                },
            }),
        }
        .json()
    }
    #[test]
    fn mismatch_reports_the_source_point_until_the_view_changes() {
        let input = ComparisonInput::new(true);
        let source = input.gesture(1, ComparisonAction::Press, 0.4, 0.6, 0, 0);
        let target = input.answer(1, answer(&source.steps[0]));
        let q = Probe::parse(target.steps[0].question.as_ref().unwrap()).unwrap();
        let blocked = input.answer(0, Reply::stopped(q.id, Reason::Control).json());
        assert_eq!(blocked.reason, Some(ComparisonPause::Control));
        assert_eq!(blocked.problem, Some(0));
        assert_eq!(blocked.leader, 1);
        assert!(blocked.steps.is_empty());
        let mark = blocked.mismatch_point.unwrap();
        assert!((mark.x - 0.4).abs() < 0.0001);
        assert!((mark.y - 0.6).abs() < 0.0001);
        let resized = input.invalidate(1, true);
        assert_eq!(resized.reason, blocked.reason);
        assert!(resized.mismatch_point.is_none());
    }
    #[test]
    fn only_a_real_pair_of_answers_can_release_input() {
        let input = ComparisonInput::new(true);
        let source = input.gesture(1, ComparisonAction::Press, 0.4, 0.6, 0, 0);
        assert_eq!(source.steps[0].pane, 1);
        let reply = answer(&source.steps[0]);
        assert!(input.answer(0, reply.clone()).steps.is_empty());
        let target = input.answer(1, reply);
        assert_eq!(target.steps[0].pane, 0);
        let applied = input.answer(0, answer(&target.steps[0]));
        assert_eq!(applied.steps.len(), 2);
        assert!((applied.steps[0].x - 0.8).abs() < 0.0001);
        assert!((applied.steps[1].x - 0.4).abs() < 0.0001);
        let interrupted = input.invalidate(1, true);
        assert_eq!(interrupted.reason, Some(ComparisonPause::Layout));
        assert_eq!(interrupted.steps.len(), 2);
        assert!(
            interrupted
                .steps
                .iter()
                .all(|s| s.action == ComparisonAction::Cancel)
        );
        assert!(input.pause().steps.is_empty());
        assert_eq!(input.resume(0).leader, 0);
    }
    #[test]
    fn sample_requests_only_exchange_probes_in_two_rounds() {
        let input = ComparisonInput::new(true);
        assert!(input.sample_text(0, 0.8, 0.3).steps.is_empty());
        let first = input.sample_text(1, 0.8, 0.3);
        assert_eq!(first.steps.len(), 1);
        assert_eq!(first.steps[0].pane, 1);
        let second = input.answer(1, answer(&first.steps[0]));
        assert_eq!(second.steps.len(), 1);
        assert_eq!(second.steps[0].pane, 0);
        let insert = input.answer(0, answer(&second.steps[0]));
        assert_eq!(insert.steps.len(), 2);
        for step in first.steps.iter().chain(&second.steps).chain(&insert.steps) {
            assert!(step.action == ComparisonAction::Inspect);
            assert!(!step.question.as_ref().unwrap().contains("Café"));
        }
        for step in insert.steps.iter().rev() {
            assert!(step.question.as_ref().unwrap().contains("InsertSample"));
            assert!(input.answer(step.pane, answer(step)).steps.is_empty());
        }
        assert!(input.settled());
        let invalid = input.sample_text(1, f64::NAN, 0.5);
        assert_eq!(invalid.reason, Some(ComparisonPause::Layout));
        assert!(invalid.steps.is_empty());
    }
    #[test]
    fn native_messages_cannot_inject_commands() {
        let input = ComparisonInput::new(false);
        for invalid in ["{}", r#"{"id":2,"result":{"Ok":{"action":"Release"}}}"#] {
            let reply = input.answer(0, invalid.into());
            assert!(reply.steps.is_empty());
            assert_eq!(reply.reason, Some(ComparisonPause::Interrupted));
            input.resume(0);
        }
        assert!(
            input
                .gesture(0, ComparisonAction::Inspect, 0.5, 0.5, 0, 0)
                .steps
                .is_empty()
        );
        assert!(input.tick().reason.is_some());
    }
}
