//! The leading pane never waits. The others follow when they can.
use mellow_compare::*;

const HERE: Point = Point { x: 1000, y: 2222 };
const THERE: Point = Point { x: 30000, y: 10000 };

fn target(name: u32) -> Target {
    Target {
        origin: [7, 7],
        keys: [[1, 1], [name, 1], [0; 2], [0; 2], [name, 9], [0; 2], [3, 3]],
        within: HERE,
        flags: Target::LABELLED | Target::ORDINARY,
        context: Some(Context::default()),
        ..Target::default()
    }
}

fn hit(id: std::num::NonZeroU32, at: Point, target: Target) -> Reply {
    Reply::Hit {
        id,
        result: Ok(Sample {
            at,
            area: Area([i32::from(at.x) - 500, i32::from(at.y) - 500, 1000, 1000]),
            target,
            ..Sample::default()
        }),
    }
}

fn asks_for(probe: &Probe, name: u32) -> bool {
    let expected = probe.expected.as_ref();
    expected.is_some_and(|target| target.keys[1] == [name, 1])
}

fn act(action: Action) -> Gesture {
    Gesture { at: HERE, action }
}

fn typed(ticket: u32) -> Action {
    Action::Typed(Typed {
        ticket,
        submits: false,
        presses: false,
        down: true,
        text: true,
        moves: false,
        local: false,
    })
}

type Page = Box<dyn Fn(usize, &Probe) -> Option<Reply>>;

/// Both sides of the conversation. `page` answers for each pane.
struct Lab {
    replay: Replay,
    now: u64,
    page: Page,
    sent: Vec<(usize, Command)>,
    /// The answer that each input was tied to.
    tied: Vec<(usize, Option<std::num::NonZeroU32>)>,
    /// Keys that each page has handled, and the document it shows.
    beats: Vec<u32>,
    documents: Vec<u32>,
    /// Questions, and if one about a frame came with its surroundings.
    asked: Vec<(usize, Purpose)>,
    frames: Vec<(usize, bool)>,
    /// This pane's page is too busy to handle a key.
    busy: Option<usize>,
}

impl Lab {
    fn new(count: usize, page: impl Fn(usize, &Probe) -> Option<Reply> + 'static) -> Self {
        let mut replay = Replay::new(count, 0).unwrap();
        replay.set_mode(Mode::Mirror);
        for pane in 0..count {
            replay.place(pane, here(1, 1));
        }
        Self {
            replay,
            now: 1000,
            page: Box::new(page),
            sent: Vec::new(),
            tied: Vec::new(),
            beats: vec![0; count],
            documents: vec![1; count],
            asked: Vec::new(),
            frames: Vec::new(),
            busy: None,
        }
    }

    fn run(&mut self, commands: Vec<Instruction>) {
        let mut queue = std::collections::VecDeque::from(commands);
        while let Some(Instruction {
            pane,
            command,
            answer,
            ..
        }) = queue.pop_front()
        {
            if let Command::Inspect(probe) = &command {
                self.asked.push((pane, probe.purpose));
                if probe.purpose == Purpose::Frame {
                    let context = probe.expected.as_ref().unwrap().context;
                    self.frames.push((pane, context.is_some()));
                }
                if let Some(mut reply) = (self.page)(pane, probe) {
                    if let Reply::Hit {
                        result: Ok(sample), ..
                    } = &mut reply
                    {
                        sample.beat = self.beats[pane];
                        sample.page = [pane as u32 + 1, self.documents[pane]];
                    }
                    queue.extend(self.replay.answer(self.now, pane, reply));
                }
            } else {
                let down = match &command {
                    Command::Deliver(Gesture {
                        action: Action::Typed(typed),
                        ..
                    }) => typed.down,
                    Command::Deliver(Gesture {
                        action: Action::Navigation(_),
                        ..
                    }) => true,
                    _ => false,
                };
                if down && self.busy != Some(pane) {
                    self.beats[pane] += 1;
                }
                self.tied.push((pane, answer));
                self.sent.push((pane, command));
            }
        }
    }

    fn input(&mut self, gesture: Gesture) {
        let commands = self.replay.input(self.now, self.replay.leader(), gesture);
        self.run(commands);
        // The others look twice before they press.
        if matches!(gesture.action, Action::Press | Action::Release) {
            self.wait(60);
        }
    }

    fn act(&mut self, action: Action) {
        self.input(act(action));
    }

    fn wait(&mut self, ms: u64) {
        for _ in 0..ms.div_ceil(20) {
            self.now += 20;
            let commands = self.replay.tick(self.now);
            self.run(commands);
        }
    }

    fn got(&mut self, pane: usize) -> Vec<Action> {
        let (mine, rest) = std::mem::take(&mut self.sent)
            .into_iter()
            .partition(|(i, _)| *i == pane);
        self.sent = rest;
        let mine: Vec<(usize, Command)> = mine;
        mine.into_iter()
            .filter_map(|(_, command)| match command {
                Command::Deliver(gesture) => Some(gesture.action),
                _ => None,
            })
            .collect()
    }
}

fn here(origin: u64, address: u64) -> Place {
    Place {
        origin,
        address,
        document: address,
        ready: true,
    }
}

fn same(pane: usize, probe: &Probe) -> Option<Reply> {
    Some(hit(
        probe.id,
        if pane == 0 { probe.at } else { THERE },
        target(5),
    ))
}

#[test]
fn a_group_needs_two_panes_and_a_leader_among_them() {
    assert!(Replay::new(1, 0).is_none());
    assert!(Replay::new(2, 2).is_none());
    let mut replay = Replay::new(3, 2).unwrap();
    assert!(replay.input(2, 0, act(Action::Press)).is_empty());
    assert!(!replay.input(3, 2, act(Action::Press)).is_empty());
}

#[test]
fn a_click_reaches_the_leader_even_if_no_other_pane_ever_answers() {
    let mut lab = Lab::new(3, |pane, probe| {
        (pane == 0).then(|| hit(probe.id, probe.at, target(5)))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    assert_eq!(lab.got(0), [Action::Press, Action::Release]);
    lab.wait(20_000);
    assert!(lab.got(1).is_empty() && lab.got(2).is_empty());
    assert!(matches!(lab.replay.link(1), Link::LeftOut(_)));
    assert!(lab.replay.stopped().is_none());
}

#[test]
fn a_page_that_hangs_still_gets_its_own_input_once() {
    let mut lab = Lab::new(2, |_, _| None);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(4));
    assert!(lab.got(0).is_empty());
    lab.wait(1700);
    assert!(lab.got(0).is_empty());
    lab.wait(2400);
    assert_eq!(lab.got(0), [Action::Press, Action::Release, typed(4)]);
    lab.wait(900);
    assert!(lab.got(0).is_empty() && lab.got(1).is_empty());
}

#[test]
fn a_pane_that_missed_a_click_gets_no_more_until_both_show_a_new_page() {
    use std::cell::Cell;
    thread_local!(static MISSING: Cell<bool> = const { Cell::new(true) });
    let mut lab = Lab::new(3, |pane, probe| {
        if pane == 2 && MISSING.get() {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        same(pane, probe)
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    assert_eq!(lab.got(1), [Action::Press, Action::Release]);
    assert_eq!(lab.replay.link(1), Link::Linked);
    assert_eq!(lab.replay.link(2), Link::Waiting);
    assert_eq!(lab.replay.mismatch_point(), Some(HERE));
    lab.wait(6000);
    assert_eq!(lab.replay.link(2), Link::LeftOut(Reason::Control));
    assert!(lab.got(2).is_empty());
    // The next control is there, but what it is about may have changed.
    MISSING.set(false);
    let all = |lab: &mut Lab| {
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.act(typed(1));
        lab.act(Action::Navigation(Key::Tab));
        lab.wait(6000);
        lab.sent.retain(|(pane, _)| *pane == 2);
        lab.got(2)
    };
    assert!(all(&mut lab).is_empty());
    assert_eq!(lab.replay.link(2), Link::LeftOut(Reason::Control));
    // It still moves along.
    lab.act(Action::Wheel { dx: 0, dy: 9 });
    lab.act(Action::Motion);
    lab.wait(100);
    assert_eq!(lab.got(2), [Action::Wheel { dx: 0, dy: 9 }, Action::Motion]);
    // One new page isn't enough, in front or here.
    let page = |document| Place {
        document,
        ..here(1, 1)
    };
    for (lead, own, follows) in [(2, 1, false), (2, 2, false), (3, 3, true)] {
        for (pane, document) in [(0, lead), (1, lead), (2, own)] {
            lab.replay.invalidate(pane, Reason::Page);
            lab.replay.place(pane, page(document));
            lab.documents[pane] = document as u32;
        }
        assert_eq!(!all(&mut lab).is_empty(), follows, "{lead} {own}");
    }
    assert_eq!(lab.replay.link(2), Link::Linked);
    assert_eq!(lab.replay.mismatch_point(), None);
}

#[test]
fn a_control_that_appears_later_gets_the_whole_click_once() {
    use std::cell::Cell;
    thread_local!(static TRIES: Cell<u32> = const { Cell::new(0) });
    let mut lab = Lab::new(2, |pane, probe| {
        if pane == 1 && probe.purpose == Purpose::Press {
            TRIES.set(TRIES.get() + 1);
            if TRIES.get() < 6 {
                return Some(Reply::stopped(probe.id, Reason::Control));
            }
        }
        same(pane, probe)
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(400);
    assert!(lab.got(1).is_empty());
    lab.wait(2000);
    assert_eq!(lab.got(1), [Action::Press, Action::Release]);
    assert_eq!(lab.replay.link(1), Link::Linked);
    lab.wait(3000);
    assert!(lab.got(1).is_empty());
}

/// A button that may be a cookie choice, in the page or in a frame of it.
fn choice(probe: &Probe, at: Point, consent: bool, inside: bool) -> Option<Reply> {
    if inside && (probe.frame.is_empty() || probe.purpose == Purpose::Cover) {
        return Some(Reply::Frame {
            id: probe.id,
            frame: FrameRef { id: 4 },
            area: Area::WHOLE,
            at: probe.at,
            target: target(9),
        });
    }
    let mut target = target(5);
    if consent {
        target.flags |= Target::CONSENT;
    }
    Some(hit(probe.id, at, target))
}

const CHOICES: [(bool, bool); 4] = [(true, true), (true, false), (false, true), (false, false)];

#[test]
fn only_a_cookie_choice_in_a_frame_outlives_the_page_it_was_made_on() {
    for (consent, inside) in CHOICES {
        let clicks = if consent && inside { 2 } else { 0 };
        let mut lab = Lab::new(2, move |pane, probe| {
            if pane == 1 {
                return Some(Reply::stopped(probe.id, Reason::Control));
            }
            choice(probe, HERE, consent, inside)
        });
        lab.act(Action::Press);
        lab.act(Action::Release);
        // The page moves on before the dialog opened in the other pane.
        assert!(lab.replay.invalidate(0, Reason::Page).is_empty());
        lab.replay.place(0, here(1, 2));
        assert!(lab.replay.invalidate(1, Reason::Page).is_empty());
        lab.replay.place(1, here(1, 2));
        lab.page = Box::new(move |_, probe| choice(probe, THERE, consent, inside));
        lab.wait(1000);
        assert_eq!(lab.got(1).len(), clicks, "{consent} {inside}");
    }
}

#[test]
fn another_origin_never_gets_input() {
    // The app knows where a pane is.
    let mut lab = Lab::new(2, same);
    lab.replay.place(1, here(2, 1));
    lab.act(Action::Motion);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(1));
    lab.act(Action::Wheel { dx: 0, dy: 90 });
    lab.wait(20_000);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Page));
    // A frame reports its own origin, which has to agree as well.
    let mut lab = Lab::new(2, |pane, probe| {
        let mut target = target(5);
        target.origin = [7, pane as u32];
        Some(hit(probe.id, THERE, target))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(1));
    lab.wait(20_000);
    assert!(lab.got(1).is_empty());
}

#[test]
fn input_waits_for_a_page_that_is_still_loading() {
    let mut lab = Lab::new(2, same);
    lab.replay.place(
        1,
        Place {
            ready: false,
            ..here(1, 1)
        },
    );
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(3));
    lab.wait(3000);
    assert!(lab.got(1).is_empty());
    lab.replay.place(1, here(1, 1));
    lab.wait(100);
    assert_eq!(lab.got(1), [Action::Press, Action::Release, typed(3)]);
}

#[test]
fn a_private_control_stops_the_group_before_anything_is_sent() {
    for flag in [Target::SECRET, Target::GUARD] {
        let mut lab = Lab::new(2, move |_, probe| {
            let mut target = target(5);
            target.flags |= flag;
            Some(hit(probe.id, probe.at, target))
        });
        lab.act(Action::Press);
        lab.act(Action::Release);
        assert!(lab.sent.is_empty());
        assert_eq!(
            lab.replay.stopped(),
            Some(Stopped {
                pane: 0,
                reason: Reason::Sensitive
            })
        );
        assert!(lab.replay.needs_decision());
        lab.replay.separate();
        assert!(!lab.replay.needs_decision());
        assert!(lab.replay.resume(1));
        assert_eq!(lab.replay.leader(), 1);
    }
}

#[test]
fn a_follower_with_a_private_control_never_gets_the_click_or_the_key() {
    let mut lab = Lab::new(2, |pane, probe| {
        let mut target = target(5);
        if pane == 1 {
            target.flags |= Target::SECRET;
        }
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(1));
    lab.wait(6000);
    assert_eq!(lab.got(0).len(), 3);
    assert!(lab.got(1).is_empty());
}

#[test]
fn text_for_a_password_stays_and_enter_does_not_send_it() {
    let mut lab = Lab::new(2, |_, probe| {
        let mut target = target(5);
        target.flags |= Target::SECRET | Target::GUARD;
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(typed(1));
    lab.act(typed(2));
    assert_eq!(lab.got(0), [typed(1), typed(2)]);
    assert!(lab.replay.kept_private() && lab.replay.stopped().is_none());
    let enter = Action::Typed(Typed {
        ticket: 3,
        submits: true,
        presses: true,
        down: true,
        text: false,
        moves: false,
        local: false,
    });
    lab.act(enter);
    assert!(lab.got(0).is_empty() && lab.got(1).is_empty());
    assert_eq!(lab.replay.stopped().unwrap().reason, Reason::Sensitive);
}

#[test]
fn an_unfinished_word_stays_in_the_leading_pane() {
    let mut lab = Lab::new(2, same);
    let preedit = Action::Typed(Typed {
        ticket: 9,
        submits: false,
        presses: false,
        down: true,
        text: false,
        moves: false,
        local: true,
    });
    lab.act(preedit);
    lab.act(typed(10));
    assert_eq!(lab.got(0), [preedit, typed(10)]);
    assert_eq!(lab.got(1), [typed(10)]);
}

#[test]
fn a_switch_that_is_already_right_is_left_alone() {
    let mut lab = Lab::new(2, |pane, probe| {
        let mut target = target(5);
        target.state = [1, pane as u32 + 1];
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    assert_eq!(lab.got(0), [Action::Press, Action::Release]);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::Linked);
}

#[test]
fn keys_keep_their_order_while_a_field_is_still_missing() {
    use std::cell::Cell;
    thread_local!(static OPEN: Cell<bool> = const { Cell::new(false) });
    let mut lab = Lab::new(2, |pane, probe| {
        if pane == 1 && !OPEN.get() {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        same(pane, probe)
    });
    for ticket in 1..=4 {
        lab.act(typed(ticket));
    }
    lab.wait(600);
    assert!(lab.got(1).is_empty());
    OPEN.set(true);
    lab.wait(300);
    assert_eq!(lab.got(1), [typed(1), typed(2), typed(3), typed(4)]);
}

#[test]
fn the_question_goes_through_each_frame_and_the_answer_comes_back_out() {
    let frame = |id| FrameRef { id };
    let mut lab = Lab::new(2, move |pane, probe| {
        // The other page has its frame further down the list, on the right.
        let index = if pane == 0 { 3 } else { 1 };
        let area = if pane == 0 {
            Area([0, 0, 32768, 32768])
        } else {
            Area([32768, 32768, 32767, 32767])
        };
        Some(if probe.frame.is_empty() {
            assert_eq!(
                pane == 1,
                matches!(probe.purpose, Purpose::Frame | Purpose::Cover),
                "a follower looks for the frame itself"
            );
            Reply::Frame {
                id: probe.id,
                frame: frame(index),
                area,
                at: Point { x: 2000, y: 4444 },
                target: target(40),
            }
        } else {
            assert_eq!(probe.frame, [frame(index)]);
            hit(
                probe.id,
                if pane == 0 {
                    probe.at
                } else {
                    Point { x: 65535, y: 0 }
                },
                target(5),
            )
        })
    });
    lab.act(Action::Press);
    let Some((1, Command::Deliver(gesture))) = lab.sent.last() else {
        panic!("{:?}", lab.sent)
    };
    // The right edge of a frame in the lower right corner.
    assert_eq!(gesture.at.x, 65535);
    assert_eq!(gesture.at.y, 32768);
    let Some((0, Command::Deliver(gesture))) = lab.sent.first() else {
        panic!("{:?}", lab.sent)
    };
    assert_eq!(gesture.at, HERE);
}

#[test]
fn a_drag_follows_the_same_part_of_a_control_of_another_size() {
    let mut lab = Lab::new(2, |pane, probe| {
        Some(Reply::Hit {
            id: probe.id,
            result: Ok(Sample {
                at: if pane == 0 {
                    probe.at
                } else {
                    Point { x: 20000, y: 2222 }
                },
                area: if pane == 0 {
                    Area([0, 0, 10000, 4000])
                } else {
                    Area([18000, 0, 20000, 4000])
                },
                target: target(5),
                ..Sample::default()
            }),
        })
    });
    lab.act(Action::Press);
    lab.input(Gesture {
        at: Point { x: 6000, y: 2222 },
        action: Action::Motion,
    });
    lab.input(Gesture {
        at: Point { x: 9000, y: 2222 },
        action: Action::Release,
    });
    let x = lab
        .sent
        .iter()
        .filter(|(pane, _)| *pane == 1)
        .map(|(_, command)| match command {
            Command::Deliver(gesture) => gesture.at.x,
            other => panic!("{other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(x, [20000, 30000, 36000]);
}

#[test]
fn a_shaky_click_ends_on_the_control_it_began_on() {
    let mut lab = Lab::new(2, same);
    lab.act(Action::Press);
    lab.input(Gesture {
        at: Point { x: 1100, y: 2300 },
        action: Action::Motion,
    });
    lab.input(Gesture {
        at: Point { x: 1100, y: 2300 },
        action: Action::Release,
    });
    let follower = lab
        .sent
        .iter()
        .filter(|(pane, _)| *pane == 1)
        .collect::<Vec<_>>();
    assert!(matches!(follower.as_slice(), [
        (_, Command::Deliver(Gesture { at: down, action: Action::Press })),
        (_, Command::Deliver(Gesture { at: up, action: Action::Release })),
    ] if down == up));
}

#[test]
fn a_wheel_moves_every_pane_at_once_and_lines_them_up_afterwards() {
    let mut lab = Lab::new(2, |_, probe| {
        let mut target = target(5);
        target.offset = 900;
        Some(hit(probe.id, probe.at, target))
    });
    let wheel = Action::Wheel { dx: 0, dy: 40 };
    for _ in 0..3 {
        lab.act(wheel);
    }
    assert_eq!(lab.got(0), [wheel; 3]);
    assert_eq!(lab.got(1), [wheel; 3]);
    use std::cell::RefCell;
    thread_local!(static ASKED: RefCell<Vec<(usize, Purpose)>> = const { RefCell::new(Vec::new()) });
    lab.page = Box::new(|pane, probe| {
        ASKED.with_borrow_mut(|asked| asked.push((pane, probe.purpose)));
        let mut target = target(5);
        target.offset = 900;
        if probe.purpose == Purpose::AlignY {
            assert_eq!(probe.expected.as_ref().unwrap().offset, 900);
        }
        Some(hit(probe.id, probe.at, target))
    });
    lab.wait(1000);
    // The list and the page around it, twice. Never another wheel.
    let asked = ASKED.take();
    assert_eq!(
        asked
            .iter()
            .filter(|a| **a == (0, Purpose::MeasureY))
            .count(),
        4
    );
    assert_eq!(
        asked.iter().filter(|a| **a == (1, Purpose::AlignY)).count(),
        4
    );
    assert!(lab.sent.is_empty() && lab.replay.settled());
}

#[test]
fn a_finger_slides_every_list_from_its_own_start() {
    let mut lab = Lab::new(2, same);
    let to = Point { x: 1000, y: 1222 };
    let commands = lab.replay.begin_swipe(lab.now, 0, HERE, to, false);
    lab.run(commands);
    lab.input(Gesture {
        at: Point { x: 1000, y: 222 },
        action: Action::Release,
    });
    let slides = lab
        .sent
        .iter()
        .filter_map(|(pane, command)| match command {
            Command::Slide { from, to, release } => {
                Some((*pane, i32::from(to.y) - i32::from(from.y), *release))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        slides,
        [
            (0, -1000, false),
            (1, -1000, false),
            (0, -2000, true),
            (1, -2000, true)
        ]
    );
}

#[test]
fn a_flick_that_ended_before_a_pane_answered_keeps_its_length_there() {
    let mut lab = Lab::new(2, same);
    let to = Point { x: 1000, y: 1222 };
    let mut commands = lab.replay.begin_swipe(lab.now, 0, HERE, to, false);
    commands.extend(lab.replay.input(
        lab.now,
        0,
        Gesture {
            at: to,
            action: Action::Release,
        },
    ));
    let mut late = Vec::new();
    while let Some(Instruction { pane, command, .. }) = commands.pop() {
        let Command::Inspect(probe) = command else {
            continue;
        };
        let reply = same(pane, &probe).unwrap();
        if pane == 0 {
            commands.extend(lab.replay.answer(lab.now, pane, reply));
        } else {
            late.push(reply);
        }
    }
    let commands = lab.replay.answer(lab.now, 1, late.remove(0));
    lab.run(commands);
    let slides = lab.sent.iter().filter_map(|(pane, command)| match command {
        Command::Slide { from, to, .. } => Some((*pane, i32::from(to.y) - i32::from(from.y))),
        _ => None,
    });
    assert_eq!(slides.collect::<Vec<_>>(), [(1, -1000), (1, -1000)]);
}

#[test]
fn a_new_document_drops_a_click_that_was_meant_for_the_old_one() {
    let mut lab = Lab::new(2, |_, _| None);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(6));
    let commands = lab.replay.invalidate(0, Reason::Page);
    lab.run(commands);
    lab.wait(1000);
    assert_eq!(lab.got(0), [typed(6)]);
    assert!(lab.replay.settled());
}

#[test]
fn stopping_lifts_a_held_button_in_every_pane_that_has_one() {
    let mut lab = Lab::new(3, |pane, probe| {
        if pane == 2 {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        same(pane, probe)
    });
    lab.act(Action::Press);
    lab.sent.clear();
    let commands = lab.replay.stop(0, Reason::Paused);
    assert_eq!(commands.iter().map(|c| c.pane).collect::<Vec<_>>(), [0, 1]);
    assert!(commands.iter().all(|c| c.command == Command::Cancel));
    lab.act(Action::Release);
    lab.wait(6000);
    assert!(lab.sent.is_empty());
}

#[test]
fn late_and_foreign_answers_change_nothing() {
    let mut replay = Replay::new(2, 0).unwrap();
    for pane in 0..2 {
        replay.place(pane, here(1, 1));
    }
    let commands = replay.input(5, 0, act(Action::Press));
    let [
        Instruction {
            pane: 0,
            command: Command::Inspect(probe),
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("{commands:?}")
    };
    let reply = hit(probe.id, HERE, target(5));
    assert!(replay.answer(6, 1, reply.clone()).is_empty());
    assert!(replay.answer(6, 5, reply.clone()).is_empty());
    // The press, in front only. Nobody else is asked about it.
    assert_eq!(replay.answer(7, 0, reply.clone()).len(), 1);
    assert!(replay.answer(8, 0, reply).is_empty());
    let size = Reply::Viewport {
        id: probe.id,
        viewport: Viewport {
            width: 10.try_into().unwrap(),
            height: 10.try_into().unwrap(),
        },
    };
    assert_eq!(size.hit(), Err(Reason::Layout));
}

#[test]
fn keys_still_waiting_when_a_pane_joins_the_next_page_are_dropped() {
    use std::cell::Cell;
    thread_local!(static SLOW: Cell<bool> = const { Cell::new(true) });
    let mut lab = Lab::new(2, |pane, probe| {
        if pane == 1 && SLOW.get() {
            return None;
        }
        same(pane, probe)
    });
    for ticket in 1..=3 {
        lab.act(typed(ticket));
    }
    // The leader submitted its search. The other pane was sent there.
    lab.replay.invalidate(0, Reason::Page);
    lab.replay.place(0, here(1, 2));
    lab.replay.invalidate(1, Reason::Page);
    lab.replay.place(1, here(1, 2));
    SLOW.set(false);
    lab.wait(3000);
    assert!(lab.got(1).is_empty());
    lab.act(typed(4));
    assert_eq!(lab.got(1), [typed(4)]);
}

#[test]
fn a_key_is_looked_up_once_and_comes_up_where_it_went_down() {
    use std::cell::Cell;
    thread_local!(static ASKED: Cell<u32> = const { Cell::new(0) });
    let mut lab = Lab::new(2, |pane, probe| {
        ASKED.set(ASKED.get() + 1);
        same(pane, probe)
    });
    let up = |ticket| {
        Action::Typed(Typed {
            ticket,
            submits: false,
            presses: false,
            down: false,
            text: false,
            moves: false,
            local: false,
        })
    };
    lab.act(typed(1));
    lab.act(up(2));
    // Once before the key in each pane, and once after it in front.
    assert_eq!(ASKED.get(), 3);
    assert_eq!(lab.got(0), [typed(1), up(2)]);
    assert_eq!(lab.got(1), [typed(1), up(2)]);
    // A key that went down before a click is asked about again.
    lab.act(typed(3));
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(up(4));
    assert_eq!(lab.got(1).last(), Some(&up(4)));
}

#[test]
fn a_later_click_waits_for_the_one_before_it() {
    let mut lab = Lab::new(2, |pane, probe| {
        // The control at the top exists in one pane only.
        if pane == 1 && asks_for(probe, 1) {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        let name = if pane == 0 && probe.at == HERE { 1 } else { 2 };
        Some(hit(probe.id, probe.at, target(name)))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(500);
    assert_eq!(lab.replay.link(1), Link::Waiting);
    for action in [Action::Press, Action::Release] {
        lab.input(Gesture { at: THERE, action });
    }
    lab.act(typed(3));
    lab.wait(6000);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Control));

    // If the first one turns up in time, everything follows in its order.
    use std::cell::Cell;
    thread_local!(static TRIES: Cell<u32> = const { Cell::new(0) });
    let mut lab = Lab::new(2, |pane, probe| {
        let first = pane == 1 && asks_for(probe, 1);
        if first && TRIES.replace(TRIES.get() + 1) < 5 {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        let name = if probe.at == HERE { 1 } else { 2 };
        let at = if pane == 1 && first { HERE } else { probe.at };
        Some(hit(probe.id, at, target(name)))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    for action in [Action::Press, Action::Release] {
        lab.input(Gesture { at: THERE, action });
    }
    lab.act(typed(3));
    lab.wait(400);
    assert!(lab.got(1).is_empty());
    lab.wait(3000);
    let click = [Action::Press, Action::Release];
    assert_eq!(lab.got(1), [&click[..], &click, &[typed(3)]].concat());
    assert_eq!(lab.replay.link(1), Link::Linked);
}

// Everything a pane gets is tied to an answer of that pane.
#[test]
fn input_for_another_pane_names_the_answer_it_came_from() {
    let mut lab = Lab::new(2, same);
    lab.act(Action::Motion);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(1));
    lab.act(Action::Wheel { dx: 0, dy: 40 });
    for (pane, answer) in &lab.tied {
        assert_eq!(*pane == 1, answer.is_some());
    }
    assert!(lab.tied.iter().filter(|(pane, _)| *pane == 1).count() >= 5);
}

// A button can open a window for a form. Its address would repeat that.
#[test]
fn only_a_link_lets_a_page_open_a_window_and_only_once() {
    let link = [5, 5];
    for (address, flags, opens) in [
        (link, 0, true),
        (link, Target::ACTS, false),
        ([0; 2], 0, false),
    ] {
        let mut lab = Lab::new(2, move |_, probe| {
            let mut target = target(1);
            target.keys[5] = address;
            target.flags |= flags;
            Some(hit(probe.id, probe.at, target))
        });
        assert!(!lab.replay.followed_link(0) && !lab.replay.followed_link(1));
        lab.act(Action::Press);
        lab.act(Action::Release);
        for pane in 0..2 {
            assert_eq!(lab.replay.followed_link(pane), opens);
            assert!(!lab.replay.followed_link(pane));
        }
    }
}

#[test]
fn a_dropped_click_marks_the_pane_and_is_not_sent_again() {
    for (consent, inside) in CHOICES {
        let again = if consent && inside { 2 } else { 0 };
        let mut lab = Lab::new(2, move |_, probe| choice(probe, probe.at, consent, inside));
        lab.act(Action::Press);
        lab.act(Action::Release);
        assert_eq!(lab.got(1).len(), 2);
        let (_, answer) = *lab.tied.iter().rfind(|(pane, _)| *pane == 1).unwrap();
        // Two inputs, one answer. The second notice changes nothing.
        for _ in 0..2 {
            let commands = lab.replay.dropped(lab.now, 1, answer.unwrap());
            lab.run(commands);
        }
        assert_eq!(
            lab.replay.link(1),
            if again > 0 {
                Link::Waiting
            } else if consent {
                Link::Diverged(Reason::Page)
            } else {
                Link::LeftOut(Reason::Page)
            }
        );
        lab.wait(9000);
        assert_eq!(lab.got(1).len(), again);
    }
}

#[test]
fn a_pane_on_another_page_of_the_site_gets_no_click_and_no_key() {
    let mut lab = Lab::new(2, same);
    lab.replay.place(0, here(1, 10));
    lab.replay.place(1, here(1, 20));
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(1));
    lab.wait(20_000);
    assert_eq!(lab.got(0).len(), 3);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Page));
    // A cookie dialog in a frame is the same one on every page of a site. A
    // page that is about cookies is still a page.
    for (consent, inside) in CHOICES {
        lab.page = Box::new(move |_, probe| choice(probe, probe.at, consent, inside));
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.wait(1000);
        let clicks = if consent && inside { 2 } else { 0 };
        assert_eq!(lab.got(1).len(), clicks, "{consent} {inside}");
    }
}

#[test]
fn the_next_step_of_a_form_never_lands_on_the_step_before_it() {
    // With an address of its own, or a new document at the same address.
    for address in [2, 1] {
        let mut lab = Lab::new(2, same);
        lab.act(Action::Press);
        lab.act(Action::Release);
        assert_eq!(lab.got(1).len(), 2);
        lab.replay.invalidate(0, Reason::Page);
        let next = Place {
            document: 2,
            ..here(1, address)
        };
        lab.replay.place(0, next);
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.wait(1000);
        assert!(lab.got(1).is_empty(), "still on the first step");
        lab.replay.invalidate(1, Reason::Page);
        lab.replay.place(1, next);
        lab.wait(100);
        assert_eq!(lab.got(1), [Action::Press, Action::Release]);
    }
}

#[test]
fn space_on_a_sign_in_button_stops_like_a_click_on_it() {
    let space = |ticket, down| {
        Action::Typed(Typed {
            ticket,
            submits: false,
            presses: true,
            down,
            text: true,
            moves: false,
            local: false,
        })
    };
    let mut lab = Lab::new(2, |_, probe| {
        let mut target = target(5);
        target.flags |= Target::GUARD | Target::ACTS;
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(space(1, true));
    lab.act(space(2, false));
    assert!(lab.sent.is_empty());
    assert_eq!(lab.replay.stopped().unwrap().reason, Reason::Sensitive);
    // In the user name field it is only a space.
    let mut lab = Lab::new(2, |_, probe| {
        let mut target = target(5);
        target.flags |= Target::GUARD;
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(space(1, true));
    assert_eq!(lab.got(1), [space(1, true)]);
    // And a button that only the other page guards gets nothing.
    let mut lab = Lab::new(2, |pane, probe| {
        let mut target = target(5);
        target.flags |= Target::ACTS | if pane == 1 { Target::GUARD } else { 0 };
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(space(1, true));
    lab.wait(4000);
    assert!(lab.got(1).is_empty());
}

#[test]
fn text_only_follows_once_the_leading_page_shows_where_it_went() {
    use std::cell::Cell;
    thread_local!(static FIELD: Cell<u32> = const { Cell::new(5) });
    let page = |pane: usize, probe: &Probe| {
        let name = if pane == 0 { FIELD.get() } else { 5 };
        let mut target = target(name);
        if name == 6 {
            target.flags |= Target::SECRET;
        }
        Some(hit(probe.id, probe.at, target))
    };
    let mut lab = Lab::new(2, page);
    // The page is busy. It still says that the user name has focus.
    lab.busy = Some(0);
    lab.act(typed(1));
    lab.wait(200);
    assert_eq!(lab.got(0), [typed(1)]);
    assert!(lab.got(1).is_empty());
    // A Tab that was on its way moved focus to the password first.
    FIELD.set(6);
    lab.beats[0] += 1;
    lab.wait(200);
    assert!(lab.got(1).is_empty());
    assert!(lab.replay.kept_private());
    // The next key isn't even asked about before that is clear.
    FIELD.set(5);
    let mut lab = Lab::new(2, page);
    lab.busy = Some(0);
    let tab = Action::Navigation(Key::Tab);
    lab.act(tab);
    lab.act(typed(2));
    lab.wait(300);
    assert_eq!(lab.got(0), [tab]);
    FIELD.set(6);
    lab.beats[0] += 1;
    lab.wait(100);
    assert_eq!(lab.got(0), [typed(2)]);
    assert_eq!(lab.got(1), [tab]);
}

#[test]
fn text_the_leading_page_never_showed_stays_there() {
    let mut lab = Lab::new(2, same);
    lab.busy = Some(0);
    lab.act(typed(1));
    lab.wait(3000);
    assert_eq!(lab.got(0), [typed(1)]);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Focus));
}

#[test]
fn a_busy_follower_gets_the_next_key_after_it_handled_the_last() {
    let mut lab = Lab::new(2, same);
    lab.busy = Some(1);
    lab.act(Action::Navigation(Key::Tab));
    lab.act(typed(1));
    lab.wait(300);
    assert_eq!(lab.got(1), [Action::Navigation(Key::Tab)]);
    lab.beats[1] += 1;
    lab.wait(60);
    assert_eq!(lab.got(1), [typed(1)]);
}

#[test]
fn enter_follows_even_if_the_page_is_gone_by_then() {
    use std::cell::Cell;
    thread_local!(static GONE: Cell<bool> = const { Cell::new(false) });
    let enter = Action::Typed(Typed {
        ticket: 3,
        submits: true,
        presses: true,
        down: true,
        text: false,
        moves: false,
        local: false,
    });
    let mut lab = Lab::new(2, |pane, probe| {
        if pane == 0 && GONE.replace(true) {
            return None;
        }
        same(pane, probe)
    });
    lab.act(enter);
    assert!(lab.got(1).is_empty());
    let commands = lab.replay.invalidate(0, Reason::Page);
    lab.run(commands);
    lab.replay.place(0, here(1, 2));
    lab.wait(40);
    assert_eq!(lab.got(1), [enter]);
}

#[test]
fn an_engine_without_safe_answers_keeps_all_typing_in_front() {
    let mut lab = Lab::new(3, same);
    lab.replay.keep_keys();
    lab.act(Action::Navigation(Key::Tab));
    lab.act(Action::Press);
    lab.act(Action::Release);
    // From here on, what is in the fields differs.
    lab.act(typed(1));
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(1000);
    assert_eq!(lab.got(0).len(), 6);
    for pane in 1..3 {
        assert_eq!(lab.got(pane), [Action::Press, Action::Release]);
        assert_eq!(lab.replay.link(pane), Link::LeftOut(Reason::Focus));
    }
}

#[test]
fn a_wheel_never_reaches_a_page_of_another_site() {
    for (reason, steps) in [(Reason::Page, 0), (Reason::Control, 1)] {
        let mut lab = Lab::new(2, move |pane, probe| {
            Some(if pane == 0 {
                hit(probe.id, probe.at, target(5))
            } else {
                Reply::stopped(probe.id, reason)
            })
        });
        lab.act(Action::Wheel { dx: 0, dy: 90 });
        assert_eq!(lab.got(1).len(), steps);
    }
}

#[test]
fn equal_rows_keep_a_click_in_the_leading_pane() {
    let mut lab = Lab::new(2, |_, probe| {
        let mut target = target(5);
        target.flags |= Target::TWIN;
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(1));
    lab.wait(1000);
    assert_eq!(lab.got(0).len(), 3);
    assert!(lab.got(1).is_empty());
    assert!(matches!(lab.replay.link(1), Link::LeftOut(_)));
}

// A page with one frame. `area` is where the other pane shows that frame,
// `at` is the control inside it, and `top` is what lies on top there.
fn framed(area: Area, at: Point, top: u32) -> Lab {
    Lab::new(2, move |pane, probe| {
        let frame = |id, area| Reply::Frame {
            id: probe.id,
            frame: FrameRef { id },
            area,
            at: HERE,
            target: target(9),
        };
        Some(match (pane, probe.purpose, probe.frame.is_empty()) {
            (_, Purpose::Cover, _) if top == 0 => Reply::stopped(probe.id, Reason::Layout),
            (_, Purpose::Cover, _) => frame(top, area),
            (0, _, true) => frame(4, Area([0, 0, 65535, 65535])),
            (_, _, true) => frame(7, area),
            (0, ..) => hit(probe.id, HERE, target(5)),
            _ => hit(probe.id, at, target(5)),
        })
    })
}

#[test]
fn a_click_never_leaves_the_frame_it_was_meant_for() {
    let inside = Point { x: 30000, y: 30000 };
    let whole = Area([0, 0, 65535, 65535]);
    let click = |mut lab: Lab| {
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.wait(6000);
        assert_eq!(lab.got(0).len(), 2);
        lab.got(1).len()
    };
    assert_eq!(click(framed(whole, inside, 7)), 2);
    // Three times as high as the pane, with the control near its end.
    let tall = Area([0, 0, 65535, 3 * 65535]);
    let low = Point { x: 30000, y: 60000 };
    assert_eq!(click(framed(tall, low, 7)), 0);
    assert_eq!(click(framed(Area([0, -65535, 65535, 65535]), low, 7)), 0);
    // A dialog of the page covers it, or another frame does.
    assert_eq!(click(framed(whole, inside, 0)), 0);
    assert_eq!(click(framed(whole, inside, 8)), 0);
}

#[test]
fn a_step_that_a_pane_missed_keeps_the_next_one_from_it() {
    // The button isn't there in the other pane, or it has another page.
    for frame in [false, true] {
        let missing = move |pane: usize, probe: &Probe| {
            if pane == 1 && probe.frame.is_empty() != frame {
                return Some(Reply::stopped(probe.id, Reason::Control));
            }
            choice(probe, probe.at, false, frame)
        };
        let mut lab = Lab::new(2, missing);
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.wait(6000);
        assert!(lab.got(1).is_empty());
        // The form in front posts to its own address. Both pages now say Next.
        let next = Place {
            document: if frame { 1 } else { 2 },
            ..here(1, 1)
        };
        if !frame {
            lab.replay.invalidate(0, Reason::Page);
            lab.replay.place(0, next);
        }
        lab.documents[0] = 2;
        lab.page = Box::new(move |_, probe| choice(probe, probe.at, false, frame));
        for _ in 0..2 {
            lab.act(Action::Press);
            lab.act(Action::Release);
            lab.wait(9000);
            assert!(lab.got(1).is_empty(), "frame: {frame}");
        }
        // It follows again once both show a new page. Another page in a frame
        // of it isn't enough.
        lab.documents[1] = 2;
        for (document, clicks) in [(next.document, 0), (3, 2)] {
            for pane in 0..2 {
                lab.replay.invalidate(pane, Reason::Page);
                lab.replay.place(pane, Place { document, ..next });
            }
            lab.act(Action::Press);
            lab.act(Action::Release);
            lab.wait(100);
            assert_eq!(lab.got(1).len(), clicks, "frame: {frame}, {document}");
        }
    }
}

#[test]
fn a_frame_that_still_moves_gets_no_click_yet() {
    use std::cell::Cell;
    thread_local!(static LEFT: Cell<i32> = const { Cell::new(4) });
    LEFT.set(4);
    let mut lab = Lab::new(2, |pane, probe| {
        let cover = probe.purpose == Purpose::Cover;
        if !probe.frame.is_empty() && !cover {
            let at = if pane == 0 { probe.at } else { THERE };
            return Some(hit(probe.id, at, target(5)));
        }
        // Each look finds the banner a little higher, until it is there.
        let top = if pane == 1 { LEFT.get() * 2000 } else { 0 };
        if cover {
            LEFT.set((LEFT.get() - 1).max(0));
        }
        let top = if cover && pane == 1 {
            LEFT.get() * 2000
        } else {
            top
        };
        Some(Reply::Frame {
            id: probe.id,
            frame: FrameRef { id: 4 },
            area: Area([0, top, 65535, 65535]),
            at: HERE,
            target: target(9),
        })
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    assert!(lab.got(1).is_empty());
    lab.wait(3000);
    assert_eq!(lab.got(1), [Action::Press, Action::Release]);
    assert!(lab.replay.settled());
}

#[test]
fn a_key_for_the_page_itself_only_scrolls() {
    let key = |text, presses, moves| {
        Action::Typed(Typed {
            ticket: 1,
            submits: false,
            presses,
            down: true,
            text,
            moves,
            local: false,
        })
    };
    let ordinary = Target::ORDINARY;
    let button = Target::ACTS;
    // (text, presses, moves), and what has focus: nothing, an ordinary field,
    // an unknown one, a private one, a button, and a link.
    for (action, follows) in [
        (
            key(true, false, false),
            [false, true, false, false, false, false],
        ),
        (
            key(false, false, false),
            [false, true, false, false, false, false],
        ),
        (
            key(true, true, true),
            [true, true, false, false, true, true],
        ),
        (
            key(false, true, false),
            [false, true, false, false, true, true],
        ),
        (
            key(false, false, true),
            [true, true, false, false, true, true],
        ),
        (
            Action::Navigation(Key::Down),
            [true, true, false, false, true, true],
        ),
    ] {
        for (i, follows) in follows.into_iter().enumerate() {
            let flags = [0, ordinary, Target::UNKNOWN, Target::SECRET, button, 0][i];
            let mut lab = Lab::new(2, move |_, probe| {
                let mut target = target(5);
                target.flags = Target::LABELLED | flags;
                if i == 0 {
                    target.keys = [[0; 2]; 7];
                }
                Some(hit(probe.id, probe.at, target))
            });
            lab.act(action);
            assert_eq!(lab.got(0), [action]);
            assert_eq!(lab.got(1).len(), usize::from(follows), "{action:?} {i}");
        }
    }
}

#[test]
fn text_needs_a_field_that_both_pages_know() {
    for (lead, other, follows) in [
        (Target::ORDINARY, Target::ORDINARY, true),
        (Target::ORDINARY, Target::UNKNOWN, false),
        (Target::ORDINARY, Target::SECRET, false),
        (Target::ORDINARY, 0, false),
        (Target::UNKNOWN, Target::ORDINARY, false),
        (Target::SECRET, Target::ORDINARY, false),
    ] {
        let page = move |pane: usize, probe: &Probe| {
            let mut target = target(5);
            target.flags = Target::LABELLED | if pane == 0 { lead } else { other };
            Some(hit(probe.id, probe.at, target))
        };
        let mut lab = Lab::new(2, page);
        lab.act(typed(1));
        lab.wait(4000);
        assert_eq!(lab.got(1).len(), usize::from(follows), "{lead} {other}");
        assert_eq!(lab.replay.kept_private(), lead != Target::ORDINARY);
        // A list only passes on what was chosen under the same rule.
        let mut lab = Lab::new(2, move |pane, probe| {
            let Some(Reply::Hit {
                id,
                result: Ok(mut sample),
            }) = page(pane, probe)
            else {
                return None;
            };
            sample.target.flags |= Target::SELECT;
            if probe.purpose == Purpose::Choice {
                sample.target.state = [4, 4];
            }
            Some(Reply::Hit {
                id,
                result: Ok(sample),
            })
        });
        lab.act(Action::Navigation(Key::Down));
        lab.sent.clear();
        lab.wait(1000);
        let asked = lab
            .asked
            .iter()
            .any(|(pane, purpose)| (*pane, *purpose) == (1, Purpose::Choose));
        assert_eq!(asked, lead == Target::ORDINARY, "{lead} {other}");
    }
}

#[test]
fn a_key_after_a_link_takes_back_what_the_link_allowed() {
    for stay in [false, true] {
        let mut lab = Lab::new(2, |_, probe| {
            let mut target = target(5);
            target.keys[5] = [5, 5];
            Some(hit(probe.id, probe.at, target))
        });
        if stay {
            lab.replay.keep_keys();
        }
        lab.act(Action::Press);
        lab.act(Action::Release);
        // The letter goes to a form. Enter there could open its address.
        lab.act(typed(1));
        assert!(!lab.replay.followed_link(0), "{stay}");
    }
}

#[test]
fn what_surrounds_the_frame_of_a_cookie_dialog_may_differ() {
    for consent in [true, false] {
        let mut lab = Lab::new(2, move |_, probe| {
            let mut reply = choice(probe, probe.at, consent, true)?;
            if let Reply::Frame { target, .. } = &mut reply {
                target.context = Some(Context::default());
            }
            Some(reply)
        });
        lab.act(Action::Press);
        let asked = lab
            .frames
            .iter()
            .filter(|(pane, _)| *pane == 1)
            .collect::<Vec<_>>();
        assert!(!asked.is_empty());
        assert!(asked.iter().all(|(_, context)| *context != consent));
    }
}

const ALIGN: [Purpose; 2] = [Purpose::AlignX, Purpose::AlignY];
const CLICK: [Action; 2] = [Action::Press, Action::Release];

fn following(count: usize, page: impl Fn(usize, &Probe) -> Option<Reply> + 'static) -> Lab {
    let mut lab = Lab::new(count, page);
    lab.replay.set_mode(Mode::Follow);
    lab
}

#[test]
fn a_comparison_follows_until_the_user_wants_more() {
    let mut replay = Replay::new(2, 0).unwrap();
    assert_eq!(replay.mode(), Mode::Follow);
    replay.set_mode(Mode::Mirror);
    // Linking again after a pause keeps what the user chose. Using the panes
    // separately doesn't.
    replay.stop(0, Reason::Sensitive);
    assert!(replay.resume(1));
    assert_eq!(replay.mode(), Mode::Mirror);
    replay.stop(1, Reason::Paused);
    replay.separate();
    assert!(replay.resume(0));
    assert_eq!(replay.mode(), Mode::Follow);
}

// Whatever happens in front, and whatever the pages answer.
#[test]
fn following_never_passes_on_a_click_a_key_or_a_choice() {
    let mut seed = 7_u32;
    let mut random = move |below: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % below
    };
    let keys = [Key::Tab, Key::BackTab, Key::Left, Key::Down, Key::End];
    let mut inputs = 0;
    for round in 0..400 {
        // Every control matches everywhere, whatever it is. Just not a choice
        // about cookies.
        let flags = (random(1024) as u16) & !Target::CONSENT;
        let state = [random(3), 0];
        let mut lab = following(3, move |_, probe| {
            let mut target = target(5);
            target.flags = flags;
            target.state = state;
            if probe.purpose == Purpose::Choice {
                target.state = [9, 9];
            }
            Some(hit(probe.id, probe.at, target))
        });
        for _ in 0..40 {
            let at = Point {
                x: random(65536) as u16,
                y: random(65536) as u16,
            };
            let bits = random(64);
            let on = |bit: u32| bits & 1 << bit != 0;
            let action = match random(9) {
                0 | 1 => Action::Press,
                2 | 3 => Action::Release,
                4 => Action::Motion,
                5 => Action::Wheel { dx: 0, dy: 40 },
                6 => Action::Navigation(keys[random(5) as usize]),
                _ => Action::Typed(Typed {
                    ticket: round,
                    submits: on(0),
                    presses: on(1),
                    down: on(2),
                    text: on(3),
                    moves: on(4),
                    local: on(5),
                }),
            };
            lab.input(Gesture { at, action });
            match random(12) {
                0 => {
                    let swipe = lab.replay.begin_swipe(lab.now, 0, at, HERE, false);
                    lab.run(swipe);
                }
                1 => {
                    let sample = lab.replay.sample_text(lab.now, 0, at);
                    assert!(sample.is_empty());
                }
                2 => {
                    let align = lab.replay.realign(lab.now, 1);
                    lab.run(align);
                }
                _ => {}
            }
            lab.wait(u64::from(random(300)));
            inputs += 1;
        }
        lab.wait(4000);
        assert!(lab.replay.stopped().is_none());
        for (pane, command) in &lab.sent {
            let moves = matches!(
                command,
                Command::Deliver(Gesture {
                    action: Action::Motion | Action::Wheel { .. },
                    ..
                })
            );
            assert!(*pane == 0 || moves, "{command:?}");
        }
        for (pane, purpose) in &lab.asked {
            let looks = matches!(
                purpose,
                Purpose::Hover | Purpose::ScrollX | Purpose::ScrollY
            );
            assert!(
                *pane == 0 || looks || ALIGN.contains(purpose),
                "{purpose:?}"
            );
        }
        for pane in 1..3 {
            assert_eq!(lab.replay.link(pane), Link::Linked);
        }
    }
    assert_eq!(inputs, 16_000);
}

#[test]
fn following_repeats_a_cookie_choice_once_it_is_a_whole_click() {
    for inside in [false, true] {
        let mut lab = following(2, move |_, probe| choice(probe, probe.at, true, inside));
        lab.act(Action::Press);
        lab.wait(500);
        assert!(lab.got(1).is_empty());
        lab.act(Action::Release);
        assert_eq!(lab.got(1), CLICK);
        // Pulled away from the button, or let go beside it.
        for at in [
            Point {
                x: HERE.x + 570,
                ..HERE
            },
            THERE,
        ] {
            lab.act(Action::Press);
            lab.input(Gesture {
                at,
                action: Action::Release,
            });
            lab.act(Action::Press);
            lab.input(Gesture {
                at: THERE,
                action: Action::Motion,
            });
            lab.act(Action::Release);
            lab.wait(6000);
            assert!(lab.got(1).iter().all(|action| *action == Action::Motion));
        }
    }
}

#[test]
fn following_repeats_no_other_click() {
    let changes: [fn(&mut Target); 7] = [
        |t| t.flags &= !Target::CONSENT,
        |t| t.flags |= Target::GUARD,
        |t| t.flags |= Target::SECRET,
        |t| t.flags |= Target::TWIN,
        |t| t.context = None,
        |t| t.keys[4] = [8, 8],
        |t| t.origin = [8, 8],
    ];
    for (i, change) in changes.into_iter().enumerate() {
        for front in [true, false] {
            // The other page never says what is around a control.
            if !front && i == 4 {
                continue;
            }
            let mut lab = following(2, move |pane, probe| {
                let mut target = target(5);
                target.flags |= Target::CONSENT;
                if front || pane == 1 {
                    change(&mut target);
                }
                // A name that differs in both is still the same name.
                let fits = !front || i < 5;
                if front && pane == 1 && !fits {
                    target.keys[4] = [5, 9];
                    target.origin = [7, 7];
                }
                Some(hit(probe.id, probe.at, target))
            });
            lab.act(Action::Press);
            lab.act(Action::Release);
            lab.wait(20_000);
            assert!(lab.got(1).is_empty(), "{i} {front}");
            assert_eq!(lab.got(0), CLICK);
        }
    }
}

#[test]
fn a_late_cookie_dialog_still_gets_its_click_while_following() {
    use std::cell::Cell;
    thread_local!(static OPEN: Cell<bool> = const { Cell::new(false) });
    OPEN.set(false);
    let mut lab = following(2, |pane, probe| {
        if pane == 1 && !OPEN.get() {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        choice(probe, probe.at, true, false)
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(6000);
    assert_eq!(lab.replay.link(1), Link::Waiting);
    OPEN.set(true);
    lab.wait(400);
    assert_eq!(lab.got(1), CLICK);
    // One that never comes says so, and changes nothing else.
    OPEN.set(false);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(16_000);
    assert_eq!(lab.replay.link(1), Link::Diverged(Reason::Control));
    lab.replay.invalidate(1, Reason::Page);
    assert_eq!(lab.replay.link(1), Link::Linked);
}

#[test]
fn following_asks_nothing_about_a_password_or_a_payment() {
    let mut lab = following(2, |_, probe| {
        let mut target = target(5);
        target.flags = Target::SECRET | Target::GUARD | Target::ACTS | Target::LABELLED;
        Some(hit(probe.id, probe.at, target))
    });
    for action in CLICK.into_iter().chain([typed(1)]) {
        lab.act(action);
    }
    lab.wait(1000);
    assert!(lab.replay.stopped().is_none() && !lab.replay.kept_private());
    assert_eq!(lab.got(0), [Action::Press, Action::Release, typed(1)]);
    assert!(lab.got(1).is_empty());
}

#[test]
fn followers_scroll_along_with_keys_fingers_clicks_and_the_scrollbar() {
    let aligned = |lab: &mut Lab| {
        let count = lab
            .asked
            .iter()
            .filter(|(pane, purpose)| *pane == 1 && ALIGN.contains(purpose))
            .count();
        lab.asked.clear();
        count
    };
    let space = Action::Typed(Typed {
        ticket: 1,
        submits: false,
        presses: true,
        down: true,
        text: false,
        moves: true,
        local: false,
    });
    for action in [Action::Navigation(Key::End), space] {
        let mut lab = following(2, same);
        lab.act(action);
        lab.wait(300);
        // It doesn't wait for the page to come to rest.
        assert!(aligned(&mut lab) > 0, "{action:?}");
        lab.wait(3000);
        assert!(aligned(&mut lab) > 2, "{action:?}");
        assert!(lab.replay.settled());
    }
    // A finger on the list, for as long as it moves and a little after.
    let mut lab = following(2, same);
    let commands = lab.replay.begin_swipe(lab.now, 0, HERE, THERE, false);
    lab.run(commands);
    for step in 0..10 {
        lab.input(Gesture {
            at: Point {
                x: 1000,
                y: 9000 - step * 100,
            },
            action: Action::Motion,
        });
        lab.wait(100);
    }
    assert!(aligned(&mut lab) >= 6);
    lab.act(Action::Release);
    lab.wait(3000);
    assert!(aligned(&mut lab) >= 4);
    assert!(lab.replay.settled());
    // A link to a place further down.
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(3000);
    assert!(aligned(&mut lab) > 0);
    // Nothing of the page is under the pointer, so that is the scrollbar.
    for mode in [Mode::Follow, Mode::Mirror] {
        let mut lab = Lab::new(2, |pane, probe| {
            if probe.purpose == Purpose::Press {
                return Some(Reply::stopped(probe.id, Reason::Layout));
            }
            same(pane, probe)
        });
        lab.replay.set_mode(mode);
        lab.act(Action::Press);
        lab.wait(600);
        assert!(aligned(&mut lab) > 2, "{mode:?}");
        lab.act(Action::Release);
        lab.wait(3000);
        assert!(aligned(&mut lab) > 0, "{mode:?}");
        assert_eq!(lab.replay.link(1), Link::Linked);
        assert!(lab.replay.settled());
    }
}

#[test]
fn changing_the_mode_takes_back_what_was_under_way() {
    let mut lab = Lab::new(3, |pane, probe| {
        if pane == 2 {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        same(pane, probe)
    });
    lab.act(Action::Press);
    lab.act(typed(1));
    lab.sent.clear();
    let commands = lab.replay.set_mode(Mode::Follow);
    assert_eq!(commands.len(), 1);
    assert_eq!(
        (commands[0].pane, &commands[0].command),
        (1, &Command::Cancel)
    );
    lab.act(Action::Release);
    lab.wait(9000);
    assert!(lab.got(1).is_empty() && lab.got(2).is_empty());
    assert_eq!(lab.got(0), [Action::Release]);
    // A pane that was left out starts again when the user wants clicks again.
    lab.replay.set_mode(Mode::Mirror);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(9000);
    assert_eq!(lab.replay.link(2), Link::LeftOut(Reason::Control));
    lab.replay.set_mode(Mode::Mirror);
    assert_eq!(lab.replay.link(2), Link::Linked);
}

#[test]
fn whatever_a_pane_missed_keeps_the_next_click_from_it() {
    // The click on a row, the option of a list, a letter for the page, and
    // text in a field that stays private.
    let space = |presses, text, moves| {
        Action::Typed(Typed {
            ticket: 2,
            submits: false,
            presses,
            down: true,
            text,
            moves,
            local: false,
        })
    };
    for (what, flags, action, reason) in [
        ("a row", 0, Action::Press, Reason::Control),
        ("equal rows", Target::TWIN, Action::Press, Reason::Control),
        ("text", Target::STILL, Action::Press, Reason::Control),
        ("a shortcut", 0, space(false, true, false), Reason::Focus),
        (
            "an unknown field",
            Target::UNKNOWN,
            space(false, true, false),
            Reason::Sensitive,
        ),
        (
            "a password",
            Target::SECRET,
            space(false, true, false),
            Reason::Sensitive,
        ),
        (
            "a key on a button",
            Target::ACTS,
            space(true, false, true),
            Reason::Control,
        ),
    ] {
        use std::cell::Cell;
        thread_local!(static FIRST: Cell<bool> = const { Cell::new(true) });
        FIRST.set(true);
        let mut lab = Lab::new(2, move |pane, probe| {
            if pane == 1 && FIRST.get() {
                return Some(Reply::stopped(probe.id, Reason::Control));
            }
            let mut target = target(5);
            if FIRST.get() {
                target.flags = Target::LABELLED | flags;
            }
            Some(hit(probe.id, probe.at, target))
        });
        lab.act(action);
        if action == Action::Press {
            lab.act(Action::Release);
        }
        lab.wait(6000);
        FIRST.set(false);
        assert_eq!(lab.replay.link(1), Link::LeftOut(reason), "{what}");
        // Delete, in a toolbar that looks the same everywhere.
        for action in [Action::Press, Action::Release, typed(3)] {
            lab.act(action);
        }
        lab.wait(6000);
        assert!(lab.got(1).is_empty(), "{what}");
        // The user links them again.
        lab.replay.stop(0, Reason::Paused);
        assert!(lab.replay.resume(0));
        lab.act(Action::Press);
        lab.act(Action::Release);
        assert_eq!(lab.got(1), CLICK, "{what}");
    }
}

#[test]
fn a_key_that_went_down_elsewhere_means_nothing() {
    // Enter in a menu of the app closes it, and then comes up over the page.
    let mut lab = Lab::new(2, |pane, probe| {
        if pane == 1 && probe.purpose == Purpose::Keyboard {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        same(pane, probe)
    });
    let Action::Typed(key) = typed(1) else {
        unreachable!()
    };
    lab.act(Action::Typed(Typed {
        down: false,
        text: false,
        presses: true,
        ..key
    }));
    lab.wait(6000);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::Linked);
}

#[test]
fn a_choice_that_a_pane_missed_keeps_the_next_click_from_it() {
    use std::cell::Cell;
    thread_local!(static STATE: Cell<u32> = const { Cell::new(1) });
    let mut lab = Lab::new(2, |pane, probe| {
        if pane == 1 && probe.purpose == Purpose::Choose {
            return Some(Reply::stopped(probe.id, Reason::Control));
        }
        let mut target = target(5);
        if probe.at == HERE {
            target.flags |= Target::SELECT;
            target.state = [STATE.get(), 1];
        }
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    STATE.set(2);
    lab.wait(4000);
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Control));
    for action in CLICK {
        lab.input(Gesture { at: THERE, action });
    }
    lab.wait(6000);
    assert!(lab.got(1).is_empty());
}

#[test]
fn a_press_that_says_nothing_about_its_surroundings_stays_in_front() {
    let mut lab = Lab::new(2, |_, probe| {
        let mut target = target(5);
        target.context = None;
        Some(hit(probe.id, probe.at, target))
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(6000);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Control));
}

#[test]
fn a_drag_ends_in_the_others_when_it_leaves_the_control() {
    let slide = |lab: &mut Lab, x: u16| {
        lab.input(Gesture {
            at: Point { x, ..HERE },
            action: Action::Motion,
        })
    };
    let wide = |_: usize, probe: &Probe| {
        let Some(Reply::Hit {
            id,
            result: Ok(mut sample),
        }) = same(0, probe)
        else {
            unreachable!()
        };
        sample.area = Area([0, 2000, 20_000, 600]);
        Some(Reply::Hit {
            id,
            result: Ok(sample),
        })
    };
    // A slider keeps the pointer.
    let mut lab = Lab::new(2, wide);
    lab.act(Action::Press);
    slide(&mut lab, 9000);
    slide(&mut lab, 19_000);
    lab.input(Gesture {
        at: Point { x: 19_000, ..HERE },
        action: Action::Release,
    });
    let [down, .., up] = lab.got(1)[..] else {
        panic!()
    };
    assert_eq!([down, up], CLICK);
    assert_eq!(lab.replay.link(1), Link::Linked);
    // A row on its way to another list. That list is somewhere else here.
    let mut lab = Lab::new(2, wide);
    lab.act(Action::Press);
    slide(&mut lab, 9000);
    slide(&mut lab, 30_000);
    lab.input(Gesture {
        at: Point { x: 30_000, ..HERE },
        action: Action::Release,
    });
    lab.wait(6000);
    let sent = lab.sent.iter().filter(|(pane, _)| *pane == 1);
    let sent = sent.map(|(_, command)| command).collect::<Vec<_>>();
    assert_eq!(sent.last(), Some(&&Command::Cancel));
    assert!(!sent.iter().any(|command| matches!(
        command,
        Command::Deliver(Gesture {
            action: Action::Release,
            ..
        })
    )));
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Drag));
    lab.sent.clear();
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(6000);
    assert!(lab.got(1).is_empty());
}

#[test]
fn a_click_that_is_taken_back_beside_the_control_happens_nowhere() {
    // Two pixels from its edge, and seven off it. Too little for a drag.
    let beside = Point {
        x: HERE.x + 570,
        ..HERE
    };
    let mut lab = Lab::new(2, same);
    lab.act(Action::Press);
    assert_eq!(lab.got(1), [Action::Press]);
    lab.input(Gesture {
        at: beside,
        action: Action::Release,
    });
    lab.wait(1000);
    let sent = lab.sent.iter().filter(|(pane, _)| *pane == 1);
    assert_eq!(
        sent.map(|(_, command)| command).collect::<Vec<_>>(),
        [&Command::Cancel]
    );
    // Both pages saw the button go down and nothing else.
    assert_eq!(lab.replay.link(1), Link::Linked);
    // This one never had it, and may not get it any more.
    let mut lab = Lab::new(2, |pane, probe| {
        (pane == 0).then(|| hit(probe.id, probe.at, target(5)))
    });
    lab.act(Action::Press);
    lab.input(Gesture {
        at: beside,
        action: Action::Release,
    });
    lab.page = Box::new(same);
    lab.wait(6000);
    assert!(lab.got(1).is_empty());
    assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Control));
}

#[test]
fn a_click_on_the_very_edge_is_still_a_click() {
    let mut lab = Lab::new(2, same);
    lab.act(Action::Press);
    lab.input(Gesture {
        at: Point {
            x: HERE.x + 530,
            ..HERE
        },
        action: Action::Release,
    });
    assert_eq!(lab.got(1), CLICK);
}

#[test]
fn a_button_that_still_slides_in_gets_no_press_yet() {
    use std::cell::Cell;
    thread_local!(static LEFT: Cell<i32> = const { Cell::new(0) });
    for mode in [Mode::Follow, Mode::Mirror] {
        LEFT.set(6);
        let mut lab = Lab::new(2, |pane, probe| {
            let reply = choice(probe, probe.at, true, false);
            if pane == 0 || probe.purpose != Purpose::Press {
                return reply;
            }
            // A little further in every frame, over the place of another one.
            let left = LEFT.replace((LEFT.get() - 1).max(0));
            let at = Point {
                y: THERE.y + 400 * left as u16,
                ..THERE
            };
            choice(probe, at, true, false)
        });
        lab.replay.set_mode(mode);
        lab.act(Action::Press);
        lab.act(Action::Release);
        assert!(lab.got(1).is_empty());
        lab.wait(1000);
        let pressed = lab.sent.iter().find_map(|(pane, command)| match command {
            Command::Deliver(gesture) if *pane == 1 && gesture.action == Action::Press => {
                Some(gesture.at)
            }
            _ => None,
        });
        assert_eq!(pressed, Some(THERE), "{mode:?}");
        assert_eq!(lab.got(1), CLICK);
        assert!(lab.replay.settled());
    }
}

#[test]
fn a_press_that_something_slid_under_did_not_happen() {
    use std::cell::Cell;
    thread_local!(static ASKED: Cell<u32> = const { Cell::new(0) });
    for (mode, consent, says, again, link) in [
        // The page held it back, so a cookie choice is made once more.
        (Mode::Follow, true, Reason::Layout, true, Link::Linked),
        (
            Mode::Mirror,
            false,
            Reason::Layout,
            false,
            Link::LeftOut(Reason::Layout),
        ),
        // It went on to the next page, or got there after a while.
        (Mode::Mirror, false, Reason::Page, false, Link::Linked),
        (
            Mode::Mirror,
            false,
            Reason::Interrupted,
            false,
            Link::Linked,
        ),
    ] {
        ASKED.set(0);
        let mut lab = Lab::new(2, move |_, probe| {
            if probe.purpose == Purpose::Release {
                let first = ASKED.replace(ASKED.get() + 1) == 0;
                let reason = if first { says } else { Reason::Paused };
                return Some(Reply::stopped(probe.id, reason));
            }
            choice(probe, probe.at, consent, false)
        });
        lab.replay.set_mode(mode);
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.wait(1000);
        let count = if again { 4 } else { 2 };
        assert_eq!(lab.got(1).len(), count, "{mode:?} {says:?}");
        assert_eq!(lab.replay.link(1), link, "{mode:?} {says:?}");
        // What comes next waits for that answer.
        if mode == Mode::Mirror {
            lab.act(typed(1));
            lab.wait(100);
            assert_eq!(lab.got(1).is_empty(), link != Link::Linked);
        }
        assert!(lab.replay.settled());
    }
}

#[test]
fn a_press_that_nobody_heard_of_yet_is_never_made_twice() {
    use std::cell::Cell;
    thread_local!(static QUIET: Cell<u32> = const { Cell::new(0) });
    for (quiet, mode) in [
        (70, Mode::Follow),
        (70, Mode::Mirror),
        (u32::MAX, Mode::Follow),
    ] {
        QUIET.set(quiet);
        let mut lab = Lab::new(2, |_, probe| {
            if probe.purpose == Purpose::Release {
                let left = QUIET.replace(QUIET.get().saturating_sub(1));
                let reason = if left > 0 {
                    Reason::Interrupted
                } else {
                    Reason::Paused
                };
                return Some(Reply::stopped(probe.id, reason));
            }
            choice(probe, probe.at, true, false)
        });
        lab.replay.set_mode(mode);
        lab.act(Action::Press);
        lab.act(Action::Release);
        // Far longer than a page needs, unless it is busy.
        lab.wait(4000);
        assert_eq!(lab.got(1), CLICK, "{mode:?}");
        if quiet < u32::MAX {
            assert_eq!(lab.replay.link(1), Link::Linked);
            assert!(lab.replay.settled());
            continue;
        }
        // It can still arrive, so this document gets no other press at all.
        lab.wait(5000);
        assert_eq!(lab.replay.link(1), Link::LeftOut(Reason::Timeout));
        assert!(lab.got(1).is_empty() && lab.replay.settled());
        lab.act(Action::Press);
        lab.act(Action::Release);
        lab.wait(3000);
        assert!(lab.got(1).is_empty());
    }
}

#[test]
fn a_retry_looks_twice_again() {
    use std::cell::Cell;
    thread_local!(static ASKED: Cell<u32> = const { Cell::new(0) });
    thread_local!(static LOOKS: Cell<u32> = const { Cell::new(0) });
    ASKED.set(0);
    LOOKS.set(0);
    let mut lab = Lab::new(2, |pane, probe| {
        if probe.purpose == Purpose::Release {
            let first = ASKED.replace(ASKED.get() + 1) == 0;
            let reason = if first {
                Reason::Layout
            } else {
                Reason::Paused
            };
            return Some(Reply::stopped(probe.id, reason));
        }
        if pane == 1 && probe.purpose == Purpose::Press {
            LOOKS.set(LOOKS.get() + 1);
        }
        choice(probe, probe.at, true, false)
    });
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.wait(1500);
    assert_eq!((lab.got(1).len(), LOOKS.get(), ASKED.get()), (4, 4, 2));
}

const ALIGNS: [Purpose; 4] = [
    Purpose::MeasureX,
    Purpose::MeasureY,
    Purpose::AlignX,
    Purpose::AlignY,
];

#[test]
fn a_wheel_stays_a_wheel_and_a_touchpad_stays_a_touchpad() {
    for mode in [Mode::Follow, Mode::Mirror] {
        let mut lab = Lab::new(3, same);
        lab.replay.set_mode(mode);
        let notch = Action::Wheel { dx: 0, dy: 120 };
        let step = Action::Glide { dx: 0, dy: 7 };
        for action in [notch, step, step, notch] {
            lab.act(action);
        }
        for pane in 0..3 {
            assert_eq!(lab.got(pane), [notch, step, step, notch], "{mode:?}");
        }
    }
}

#[test]
fn steps_add_up_while_a_page_looks_and_ask_only_once() {
    let mut lab = following(2, |pane, probe| {
        (pane == 1 || probe.purpose != Purpose::ScrollY).then(|| same(pane, probe).unwrap())
    });
    // The leading page takes a while to say what is under the pointer.
    let (notch, step) = (
        Action::Wheel { dx: 0, dy: 120 },
        Action::Glide { dx: 0, dy: 7 },
    );
    for action in [step, step, step, notch, notch, step] {
        lab.act(action);
    }
    assert!(lab.got(0).is_empty());
    let id = std::num::NonZeroU32::new(1).unwrap();
    let commands = lab.replay.answer(lab.now, 0, hit(id, HERE, target(5)));
    lab.run(commands);
    // Never one sum of both kinds.
    let all = [
        step,
        Action::Glide { dx: 0, dy: 14 },
        Action::Wheel { dx: 0, dy: 240 },
        step,
    ];
    assert_eq!(lab.got(0), all);
    // The other pane looks for the list first, so more of it adds up.
    let sum = Action::Glide { dx: 0, dy: 21 };
    assert_eq!(lab.got(1), [sum, all[2], all[3]]);
    let looks = |pane| {
        let asked = lab.asked.iter();
        asked
            .filter(|ask| **ask == (pane, Purpose::ScrollY))
            .count()
    };
    assert_eq!((looks(0), looks(1)), (1, 1));
}

#[test]
fn panes_line_up_only_after_both_stand_still() {
    use std::cell::RefCell;
    thread_local!(static MOVING: RefCell<[bool; 2]> = const { RefCell::new([true; 2]) });
    let mut lab = following(2, |pane, probe| {
        if ALIGNS.contains(&probe.purpose) {
            let flags = probe.expected.as_ref().unwrap().flags;
            assert!(flags & Target::GLIDES != 0 && flags & Target::RESTS != 0);
            if MOVING.with_borrow(|moving| moving[pane]) {
                return Some(Reply::stopped(probe.id, Reason::Interrupted));
            }
        }
        same(pane, probe)
    });
    let aligned = |lab: &mut Lab, pane| {
        let count = lab
            .asked
            .iter()
            .filter(|(i, purpose)| *i == pane && ALIGNS.contains(purpose));
        let count = count.count();
        lab.asked.retain(|(i, _)| *i != pane);
        count
    };
    // Nobody is moved while the wheel still turns.
    for _ in 0..20 {
        lab.act(Action::Wheel { dx: 0, dy: 120 });
        lab.wait(100);
    }
    assert_eq!((aligned(&mut lab, 0), aligned(&mut lab, 1)), (0, 0));
    lab.wait(600);
    assert!(aligned(&mut lab, 0) > 2);
    assert_eq!(aligned(&mut lab, 1), 0);
    MOVING.set([false, true]);
    lab.wait(300);
    assert!(aligned(&mut lab, 1) > 2);
    assert!(!lab.replay.settled());
    // The next notch comes first, and what was left starts over.
    lab.got(1);
    lab.act(Action::Wheel { dx: 0, dy: 120 });
    assert_eq!(lab.got(1), [Action::Wheel { dx: 0, dy: 120 }]);
    aligned(&mut lab, 1);
    lab.wait(200);
    assert_eq!(aligned(&mut lab, 1), 0);
    MOVING.set([false, false]);
    lab.wait(1000);
    assert!(aligned(&mut lab, 1) > 0);
    assert!(lab.replay.settled());
}

#[test]
fn a_page_that_never_rests_is_lined_up_in_the_end() {
    let mut lab = following(2, |pane, probe| {
        let rests = probe
            .expected
            .as_ref()
            .is_some_and(|t| t.flags & Target::RESTS != 0);
        if rests {
            return Some(Reply::stopped(probe.id, Reason::Interrupted));
        }
        same(pane, probe)
    });
    lab.act(Action::Wheel { dx: 0, dy: 120 });
    lab.wait(9000);
    assert!(lab.asked.contains(&(1, Purpose::AlignY)));
    assert!(lab.replay.settled());
}
