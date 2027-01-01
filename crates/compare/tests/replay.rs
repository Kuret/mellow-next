//! The leading pane never waits. The others follow when they can.
use mellow_compare::*;

const HERE: Point = Point { x: 1000, y: 2222 };
const THERE: Point = Point { x: 30000, y: 10000 };

fn target(name: u32) -> Target {
    Target {
        origin: [7, 7],
        keys: [[1, 1], [name, 1], [0; 2], [0; 2], [name, 9], [0; 2], [3, 3]],
        within: HERE,
        flags: Target::LABELLED,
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
        }),
    }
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
}

impl Lab {
    fn new(count: usize, page: impl Fn(usize, &Probe) -> Option<Reply> + 'static) -> Self {
        let mut replay = Replay::new(count, 0).unwrap();
        for pane in 0..count {
            replay.place(pane, here(1, 1));
        }
        Self {
            replay,
            now: 1000,
            page: Box::new(page),
            sent: Vec::new(),
        }
    }

    fn run(&mut self, commands: Vec<Instruction>) {
        let mut queue = std::collections::VecDeque::from(commands);
        while let Some(Instruction { pane, command }) = queue.pop_front() {
            if let Command::Inspect(probe) = &command {
                if let Some(reply) = (self.page)(pane, probe) {
                    queue.extend(self.replay.answer(self.now, pane, reply));
                }
            } else {
                self.sent.push((pane, command));
            }
        }
    }

    fn input(&mut self, gesture: Gesture) {
        let commands = self.replay.input(self.now, self.replay.leader(), gesture);
        self.run(commands);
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
    assert!(matches!(lab.replay.link(1), Link::Diverged(_)));
    assert!(lab.replay.stopped().is_none());
}

#[test]
fn a_page_that_hangs_still_gets_its_own_input_once() {
    let mut lab = Lab::new(2, |_, _| None);
    lab.act(Action::Press);
    lab.act(Action::Release);
    lab.act(typed(4));
    assert!(lab.got(0).is_empty());
    lab.wait(1900);
    assert!(lab.got(0).is_empty());
    lab.wait(2400);
    assert_eq!(lab.got(0), [Action::Press, Action::Release, typed(4)]);
    lab.wait(900);
    assert!(lab.got(0).is_empty() && lab.got(1).is_empty());
}

#[test]
fn one_missed_control_leaves_the_others_following_and_rejoins_at_the_next() {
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
    assert_eq!(lab.replay.link(2), Link::Diverged(Reason::Control));
    assert!(lab.got(2).is_empty());
    MISSING.set(false);
    lab.act(Action::Press);
    lab.act(Action::Release);
    assert_eq!(lab.got(2), [Action::Press, Action::Release]);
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

#[test]
fn only_a_cookie_choice_outlives_the_page_it_was_made_on() {
    for (consent, clicks) in [(true, 2), (false, 0)] {
        let mut lab = Lab::new(2, move |pane, probe| {
            if pane == 1 {
                return Some(Reply::stopped(probe.id, Reason::Control));
            }
            let mut target = target(5);
            if consent {
                target.flags |= Target::CONSENT;
            }
            Some(hit(probe.id, HERE, target))
        });
        lab.act(Action::Press);
        lab.act(Action::Release);
        // The page moves on before the dialog opened in the other pane.
        assert!(lab.replay.invalidate(0, Reason::Page).is_empty());
        lab.replay.place(0, here(1, 2));
        assert!(lab.replay.invalidate(1, Reason::Page).is_empty());
        lab.replay.place(1, here(1, 2));
        lab.page = Box::new(move |_, probe| {
            let mut target = target(5);
            if consent {
                target.flags |= Target::CONSENT;
            }
            Some(hit(probe.id, THERE, target))
        });
        lab.wait(1000);
        assert_eq!(lab.got(1).len(), clicks);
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
    assert_eq!(lab.replay.link(1), Link::Diverged(Reason::Page));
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
    lab.wait(40);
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
    let frame = |index| FrameRef {
        index,
        width: 400,
        height: 300,
    };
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
                probe.purpose == Purpose::Frame,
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
    while let Some(Instruction { pane, command }) = commands.pop() {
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
        },
    ] = commands.as_slice()
    else {
        panic!("{commands:?}")
    };
    let reply = hit(probe.id, HERE, target(5));
    assert!(replay.answer(6, 1, reply.clone()).is_empty());
    assert!(replay.answer(6, 5, reply.clone()).is_empty());
    assert_eq!(replay.answer(7, 0, reply.clone()).len(), 2);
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
            local: false,
        })
    };
    lab.act(typed(1));
    lab.act(up(2));
    assert_eq!(ASKED.get(), 2);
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
fn a_later_click_settles_an_older_one_that_found_nothing() {
    let mut lab = Lab::new(2, |pane, probe| {
        // The control at the top exists in one pane only.
        if pane == 1 && probe.expected.as_ref().unwrap().keys[1] == [1, 1] {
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
    assert_eq!(lab.got(1), [Action::Press, Action::Release]);
    assert_eq!(lab.replay.link(1), Link::Linked);
    assert_eq!(lab.replay.mismatch_point(), None);
    lab.wait(6000);
    assert_eq!(lab.replay.link(1), Link::Linked);
}
