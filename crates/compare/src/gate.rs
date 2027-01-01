//! The only way out to a pane that follows. Nothing else can make an
//! [`Instruction`], so no path through the replay gets around this.
use super::*;

/// What the other panes do with what happens in the leading one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// They scroll along, show where the pointer is and load the address that
    /// the leading pane went to. The one click they get is a cookie choice.
    #[default]
    Follow,
    /// They get every click, key and choice that fits their page.
    Mirror,
}

/// What one pane should do next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Instruction {
    pub pane: usize,
    pub command: Command,
    /// The input is meant for the documents that gave this answer. If one of
    /// them is gone, the helper drops it and says so.
    pub answer: Option<NonZeroU32>,
    #[serde(skip)]
    checked: Checked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Checked;

/// The same before it went through the gate.
#[derive(Clone, Debug)]
pub(crate) struct Draft {
    pub pane: usize,
    pub command: Command,
    pub answer: Option<NonZeroU32>,
    pub grant: Option<Grant>,
}

/// Both pages say that this button is the same cookie choice. There is no
/// other way to get one of these.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grant(());

impl Grant {
    pub fn new(want: &Target, have: &Target) -> Option<Self> {
        let same = want.origin == have.origin
            && [0, 4, 5].iter().all(|&i| want.keys[i] == have.keys[i])
            && want.keys[4] != [0; 2];
        (same && Self::asks(want) && have.chooses()).then_some(Self(()))
    }

    /// The leading page named a cookie choice, and what is around it.
    pub fn asks(want: &Target) -> bool {
        want.chooses() && want.context.is_some()
    }
}

impl Target {
    /// A cookie choice and nothing else.
    fn chooses(&self) -> bool {
        const NEVER: u16 = Target::SECRET | Target::GUARD | Target::TWIN | Target::SELECT;
        self.is(Self::CONSENT) && !self.is(NEVER)
    }
}

pub(crate) fn pass(mode: Mode, leader: usize, drafts: Vec<Draft>) -> Vec<Instruction> {
    drafts
        .into_iter()
        .filter(|draft| {
            draft.pane == leader
                || match mode {
                    Mode::Mirror => true,
                    Mode::Follow => follows(&draft.command, draft.grant),
                }
        })
        .map(|draft| Instruction {
            pane: draft.pane,
            command: draft.command,
            answer: draft.answer,
            checked: Checked,
        })
        .collect()
}

/// Everything that a pane gets in Follow mode.
fn follows(command: &Command, grant: Option<Grant>) -> bool {
    match command {
        Command::Deliver(gesture) => match gesture.action {
            Action::Motion | Action::Wheel { .. } | Action::Glide { .. } => true,
            Action::Press | Action::Release => grant.is_some(),
            Action::Navigation(_) | Action::Typed(_) => false,
        },
        Command::Inspect(probe) => match probe.purpose {
            // These only look, or put a list at the same place. The last one
            // asks if a press arrived.
            Purpose::Hover
            | Purpose::ScrollX
            | Purpose::ScrollY
            | Purpose::AlignX
            | Purpose::AlignY
            | Purpose::Viewport
            | Purpose::Frame
            | Purpose::Cover
            | Purpose::Release => true,
            // This brings the button into view.
            Purpose::Press => probe.expected.as_ref().is_some_and(Grant::asks),
            // These move focus, change a field or start a gesture, or they
            // are only ever for the leading page.
            Purpose::Keyboard
            | Purpose::Choice
            | Purpose::Choose
            | Purpose::SampleField
            | Purpose::InsertSample
            | Purpose::PanX
            | Purpose::PanY
            | Purpose::Drag
            | Purpose::MeasureX
            | Purpose::MeasureY => false,
        },
        // A finger on the screen can do more than scroll.
        Command::Slide { .. } => false,
        // Takes something back.
        Command::Cancel => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn consent() -> Target {
        Target {
            origin: [7, 7],
            keys: [[1, 1], [0; 2], [0; 2], [0; 2], [5, 9], [0; 2], [3, 3]],
            flags: Target::CONSENT | Target::LABELLED | Target::ACTS,
            context: Some(Context::default()),
            ..Target::default()
        }
    }

    fn actions() -> Vec<Action> {
        let keys = [
            Key::Tab,
            Key::BackTab,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
        ];
        let typed = (0..64).map(|bits| {
            let on = |bit: u32| bits & 1 << bit != 0;
            Action::Typed(Typed {
                ticket: bits,
                submits: on(0),
                presses: on(1),
                down: on(2),
                text: on(3),
                moves: on(4),
                local: on(5),
            })
        });
        [
            Action::Motion,
            Action::Press,
            Action::Release,
            Action::Wheel { dx: 3, dy: -9 },
        ]
        .into_iter()
        .chain(keys.map(Action::Navigation))
        .chain(typed)
        .collect()
    }

    fn purposes() -> [Purpose; 20] {
        use Purpose::*;
        [
            Hover,
            Press,
            Drag,
            Release,
            ScrollX,
            ScrollY,
            MeasureX,
            MeasureY,
            AlignX,
            AlignY,
            Keyboard,
            Viewport,
            Frame,
            Cover,
            Choice,
            Choose,
            SampleField,
            InsertSample,
            PanX,
            PanY,
        ]
    }

    fn out(mode: Mode, pane: usize, command: &Command, grant: Option<Grant>) -> bool {
        let draft = Draft {
            pane,
            command: command.clone(),
            answer: None,
            grant,
        };
        !pass(mode, 0, vec![draft]).is_empty()
    }

    #[test]
    fn a_following_pane_gets_no_input_but_movement_and_a_cookie_choice() {
        for action in actions() {
            let command = Command::Deliver(Gesture {
                at: Point::default(),
                action,
            });
            let moves = matches!(action, Action::Motion | Action::Wheel { .. });
            let clicks = matches!(action, Action::Press | Action::Release);
            let grant = Grant::new(&consent(), &consent());
            assert!(grant.is_some());
            assert_eq!(out(Mode::Follow, 1, &command, None), moves, "{action:?}");
            assert_eq!(
                out(Mode::Follow, 1, &command, grant),
                moves || clicks,
                "{action:?}"
            );
            assert!(out(Mode::Follow, 0, &command, None), "{action:?}");
            assert!(out(Mode::Mirror, 1, &command, None), "{action:?}");
        }
        for release in [false, true] {
            let slide = Command::Slide {
                from: Point::default(),
                to: Point::default(),
                release,
            };
            let grant = Grant::new(&consent(), &consent());
            assert!(!out(Mode::Follow, 1, &slide, grant));
        }
        assert!(out(Mode::Follow, 1, &Command::Cancel, None));
    }

    #[test]
    fn a_following_pane_is_never_asked_to_change_anything() {
        use Purpose::*;
        for purpose in purposes() {
            for (expected, asks) in [
                (None, false),
                (Some(consent()), true),
                (
                    Some(Target {
                        context: None,
                        ..consent()
                    }),
                    false,
                ),
                (
                    Some(Target {
                        flags: consent().flags | Target::GUARD,
                        ..consent()
                    }),
                    false,
                ),
                (Some(Target::default()), false),
            ] {
                let command = Command::Inspect(Probe {
                    id: NonZeroU32::MIN,
                    at: Point::default(),
                    purpose,
                    frame: Vec::new(),
                    reveal: false,
                    expected,
                });
                let looks = matches!(
                    purpose,
                    Hover
                        | ScrollX
                        | ScrollY
                        | AlignX
                        | AlignY
                        | Viewport
                        | Frame
                        | Cover
                        | Release
                );
                let allowed = looks || purpose == Press && asks;
                assert_eq!(out(Mode::Follow, 1, &command, None), allowed, "{purpose:?}");
            }
        }
    }

    #[test]
    fn a_grant_needs_the_same_choice_in_both_pages() {
        assert!(Grant::new(&consent(), &consent()).is_some());
        let changes: [fn(&mut Target); 9] = [
            |t| t.flags &= !Target::CONSENT,
            |t| t.flags |= Target::GUARD,
            |t| t.flags |= Target::SECRET,
            |t| t.flags |= Target::TWIN,
            |t| t.flags |= Target::SELECT,
            |t| t.origin = [8, 8],
            |t| t.keys[0] = [2, 2],
            |t| t.keys[4] = [6, 6],
            |t| t.keys[5] = [1, 2],
        ];
        for change in changes {
            let mut other = consent();
            change(&mut other);
            assert!(Grant::new(&consent(), &other).is_none());
            assert!(Grant::new(&other, &consent()).is_none());
        }
        let bare = Target {
            context: None,
            ..consent()
        };
        assert!(Grant::new(&bare, &consent()).is_none());
        // What the other page answers says nothing about its surroundings. It
        // only answers if those are the same.
        assert!(Grant::new(&consent(), &bare).is_some());
        let silent = Target {
            keys: [[0; 2]; 7],
            ..consent()
        };
        assert!(Grant::new(&silent, &silent).is_none());
    }

    #[test]
    fn a_touchpad_is_movement_as_well() {
        let command = Command::Deliver(Gesture {
            at: Point::default(),
            action: Action::Glide { dx: 3, dy: -9 },
        });
        for mode in [Mode::Follow, Mode::Mirror] {
            assert!(out(mode, 1, &command, None));
        }
    }
}
