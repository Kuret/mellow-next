use mellow_compare::*;

const HERE: Point = Point { x: 1000, y: 2222 };
const THERE: Point = Point { x: 3333, y: 10000 };
const MARK: Target = Target {
    page: [1, 2],
    focus: [3, 4],
    node: [5, 6],
    within: HERE,
    offset: 8192,
    anchor: None,
    outer: None,
};

fn action(action: Action) -> Gesture {
    Gesture { at: HERE, action }
}

fn inspect(d: &[Instruction], pane: usize) -> Probe {
    let [
        Instruction {
            pane: p,
            command: Command::Inspect(probe),
        },
    ] = d
    else {
        panic!("{d:?}")
    };
    assert_eq!(pane, *p);
    *probe
}

fn ok(probe: Probe, at: Point) -> Reply {
    Reply::Hit {
        id: probe.id,
        result: Ok(Sample { at, target: MARK }),
    }
}

fn sample(reply: &mut Reply) -> &mut Sample {
    let Reply::Hit {
        result: Ok(sample), ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    sample
}

fn cycle(r: &mut Replay, now: u64, next: Action, purpose: Purpose) -> Vec<Instruction> {
    let s = inspect(&r.input(now, 0, action(next)), 0);
    assert_eq!(s.purpose, purpose);
    assert_eq!(s.expected, None);
    let t = inspect(&r.answer(now + 2, 0, ok(s, HERE)), 1);
    assert_eq!(t.expected, Some(MARK));
    r.answer(now + 7, 1, ok(t, THERE))
}

fn sent(a: Action) -> Vec<Instruction> {
    [HERE, THERE]
        .into_iter()
        .enumerate()
        .map(|(pane, at)| Instruction {
            pane,
            command: Command::Deliver(Gesture { at, action: a }),
        })
        .collect()
}

#[test]
fn three_engines_wait_for_each_other_never_for_themselves() {
    assert!(Replay::new(1, 0).is_none());
    assert!(Replay::new(2, 2).is_none());
    let mut r = Replay::new(3, 2).unwrap();
    assert!(r.input(2, 0, action(Action::Press)).is_empty());
    let s = inspect(&r.input(3, 2, action(Action::Press)), 2);
    assert!(r.answer(4, 0, ok(s, HERE)).is_empty());
    let targets = r.answer(5, 2, ok(s, HERE));
    assert_eq!(targets.iter().map(|x| x.pane).collect::<Vec<_>>(), [0, 1]);
    let t = inspect(&targets[..1], 0);
    assert!(r.answer(6, 1, ok(t, THERE)).is_empty());
    assert!(
        r.answer(7, 1, Reply::stopped(t.id, Reason::Page))
            .is_empty()
    );
    let result = r.answer(8, 0, ok(t, THERE));
    assert_eq!(result.len(), 3);
    for (i, item) in result.iter().enumerate() {
        assert_eq!(
            item.command,
            Command::Deliver(Gesture {
                action: Action::Press,
                at: if i == 2 { HERE } else { THERE }
            })
        );
    }
    assert!(r.answer(9, 0, ok(t, THERE)).is_empty());
}

#[test]
fn a_control_mismatch_marks_only_the_original_pointer_position() {
    for action_type in [
        Action::Press,
        Action::Motion,
        Action::Wheel { dx: 0, dy: 80 },
    ] {
        let mut r = Replay::new(3, 1).unwrap();
        let q = inspect(&r.input(0, 1, action(action_type)), 1);
        let others = r.answer(1, 1, ok(q, HERE));
        let t = inspect(&others[..1], 0);
        assert!(r.answer(2, 0, ok(t, THERE)).is_empty());
        assert_eq!(r.mismatch_point(), None);
        let mut reply = ok(t, THERE);
        sample(&mut reply).target.node[1] += 1;
        assert!(r.answer(3, 2, reply).is_empty());
        assert_eq!(r.stopped().unwrap().pane, 2);
        assert_eq!(r.mismatch_point(), Some(HERE));
        // A late answer cannot move the marker or approve a click.
        assert!(r.answer(4, 2, ok(t, THERE)).is_empty());
        assert_eq!(r.mismatch_point(), Some(HERE));
        assert!(r.resume(2));
        assert_eq!(r.mismatch_point(), None);
    }
}

#[test]
fn a_marker_never_survives_a_layout_change_navigation_or_manual_input() {
    for change in [Reason::Layout, Reason::Page, Reason::Paused] {
        let mut r = Replay::new(2, 0).unwrap();
        let q = inspect(&r.input(0, 0, action(Action::Press)), 0);
        let t = inspect(&r.answer(1, 0, ok(q, HERE)), 1);
        assert!(
            r.answer(2, 1, Reply::stopped(t.id, Reason::Control))
                .is_empty()
        );
        assert_eq!(r.mismatch_point(), Some(HERE));
        if change == Reason::Paused {
            r.separate();
        } else {
            assert!(r.invalidate(1, change).is_empty());
            assert!(r.needs_decision());
        }
        assert_eq!(r.mismatch_point(), None);
    }
}

#[test]
fn sensitive_controls_keyboard_input_and_incomplete_hits_have_no_marker() {
    let mut r = Replay::new(2, 0).unwrap();
    let q = inspect(&r.input(0, 0, action(Action::Press)), 0);
    r.answer(1, 0, Reply::stopped(q.id, Reason::Control));
    assert_eq!(r.mismatch_point(), None);
    assert!(r.resume(0));
    for (a, why) in [
        (Action::Press, Reason::Sensitive),
        (Action::Motion, Reason::Page),
        (Action::Navigation(Key::Tab), Reason::Control),
    ] {
        let q = inspect(&r.input(5, 0, action(a)), 0);
        let t = inspect(&r.answer(6, 0, ok(q, HERE)), 1);
        r.answer(7, 1, Reply::stopped(t.id, why));
        assert_eq!(r.mismatch_point(), None);
        assert!(r.resume(0));
    }
}

#[test]
fn pointer_stream_keeps_edges_ordered() {
    let mut r = Replay::new(2, 0).unwrap();
    for (i, (a, p)) in [
        (Action::Motion, Purpose::Hover),
        (Action::Press, Purpose::Press),
        (Action::Motion, Purpose::Drag),
        (Action::Release, Purpose::Release),
        (Action::Navigation(Key::Tab), Purpose::Keyboard),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(cycle(&mut r, 10 * i as u64, a, p), sent(a));
    }
    assert!(r.stop(0, Reason::Paused).is_empty());
    assert!(r.input(99, 0, action(Action::Press)).is_empty());
    assert!(r.resume(1));
    assert_eq!(r.leader(), 1);
    assert!(!r.resume(0));
    assert_eq!(
        inspect(&r.input(100, 1, action(Action::Press)), 1).purpose,
        Purpose::Press
    );
}

#[test]
fn mismatches_abort_before_either_engine_gets_the_click() {
    for (target, problem) in [
        (
            Target {
                node: [0, 0],
                ..MARK
            },
            Reason::Control,
        ),
        (
            Target {
                page: [9, 10],
                ..MARK
            },
            Reason::Page,
        ),
        (
            Target {
                focus: [1, 1],
                ..MARK
            },
            Reason::Focus,
        ),
    ] {
        let mut r = Replay::new(2, 0).unwrap();
        let s = inspect(&r.input(1, 0, action(Action::Press)), 0);
        let t = inspect(&r.answer(3, 0, ok(s, HERE)), 1);
        assert!(r.input(4, 0, action(Action::Release)).is_empty());
        assert!(
            r.answer(
                5,
                1,
                Reply::Hit {
                    id: t.id,
                    result: Ok(Sample { at: THERE, target })
                }
            )
            .is_empty()
        );
        assert_eq!(
            r.stopped(),
            Some(Stopped {
                pane: 1,
                reason: problem
            })
        );
        assert!(r.resume(0));
        assert!(r.tick(100).is_empty());
        let next = inspect(&r.input(101, 0, action(Action::Press)), 0);
        assert_ne!(s.id, next.id);
        assert!(r.answer(102, 0, ok(s, HERE)).is_empty());
    }
}

#[test]
fn a_slow_pane_cancels_the_drag_and_ignores_late_answers() {
    let mut r = Replay::new(2, 0).unwrap();
    assert_eq!(
        cycle(&mut r, 1, Action::Press, Purpose::Press),
        sent(Action::Press)
    );
    let s = inspect(&r.input(10, 0, action(Action::Motion)), 0);
    let t = inspect(&r.answer(15, 0, ok(s, HERE)), 1);
    assert!(r.input(17, 0, action(Action::Release)).is_empty());
    let cancelled = r.tick(700);
    assert_eq!(cancelled.len(), 2);
    assert!(cancelled.iter().all(|x| x.command == Command::Cancel));
    assert_eq!(
        r.stopped(),
        Some(Stopped {
            pane: 1,
            reason: Reason::Timeout
        })
    );
    assert!(r.resume(0));
    assert!(r.answer(702, 1, ok(t, THERE)).is_empty());
}

#[test]
fn a_credential_prompt_stops_input_even_if_the_other_page_is_safe() {
    for pane in 0..2 {
        let mut r = Replay::new(2, 0).unwrap();
        let s = inspect(&r.input(1, 0, action(Action::Press)), 0);
        if pane == 1 {
            inspect(&r.answer(2, 0, ok(s, HERE)), 1);
        }
        assert!(
            r.answer(3, pane, Reply::stopped(s.id, Reason::Sensitive))
                .is_empty()
        );
        assert_eq!(
            r.stopped(),
            Some(Stopped {
                pane,
                reason: Reason::Sensitive
            })
        );
    }
}

#[test]
fn wheel_events_are_delivered_once_then_relative_position_is_checked() {
    let mut r = Replay::new(2, 0).unwrap();
    assert!(r.settled());
    let wheel = Action::Wheel { dx: 0, dy: 80 };
    assert_eq!(cycle(&mut r, 0, wheel, Purpose::ScrollY), sent(wheel));
    assert!(!r.settled());
    assert!(r.tick(220).is_empty());
    let p = inspect(&r.tick(250), 0);
    assert_eq!(p.purpose, Purpose::MeasureY);
    assert_eq!(p.expected, Some(MARK));
    let next = inspect(&r.answer(260, 0, ok(p, HERE)), 1);
    assert_eq!(next.expected, Some(MARK));
    assert_eq!(next.purpose, Purpose::AlignY);
    assert!(r.answer(270, 1, ok(next, THERE)).is_empty());
    assert!(!r.settled());
    assert!(r.tick(420).is_empty());
    let last = inspect(&r.tick(460), 0);
    assert_eq!(last.purpose, Purpose::MeasureY);
    assert_eq!(last.expected, Some(MARK));
    let mut changed = ok(last, HERE);
    sample(&mut changed).target.offset = 11800;
    let anchor = ScrollAnchor {
        key: [u32::MAX, 1],
        item: 24567,
        viewport: u16::MAX / 2,
    };
    sample(&mut changed).target.anchor = Some(anchor);
    assert_eq!(Reply::parse(&changed.json()), Some(changed));
    let check = inspect(&r.answer(470, 0, changed), 1);
    assert_eq!(check.expected.unwrap().offset, 11800);
    assert_eq!(check.expected.unwrap().anchor, Some(anchor));
    assert_eq!(Probe::parse(&check.json()), Some(check));
    assert!(Probe::parse(&check.json().replace("24567", "65536")).is_none());
    assert!(Probe::parse(&check.json().replace("24567", r#""item-id""#)).is_none());
    assert!(!r.settled());
    assert!(r.answer(480, 1, ok(check, THERE)).is_empty());
    assert!(r.settled());
    assert!(r.tick(678).is_empty());
    assert_eq!(r.stopped(), None);
    let horizontal = Action::Wheel { dx: -90, dy: 0 };
    assert_eq!(
        cycle(&mut r, 680, horizontal, Purpose::ScrollX),
        sent(horizontal)
    );
    let s = inspect(&r.tick(954), 0);
    assert_eq!(s.purpose, Purpose::MeasureX);
    assert_eq!(s.expected, Some(MARK));
    let mut mismatched = ok(s, HERE);
    sample(&mut mismatched).target.node = [0; 2];
    assert!(r.answer(955, 0, mismatched).is_empty());
    assert_eq!(r.stopped(), None);
}

#[test]
fn only_a_shared_edge_can_transfer_scroll_to_a_moving_parent() {
    let outer = ScrollParent {
        node: [76, 80],
        offset: 122,
    };
    let edge = Target {
        offset: 32767,
        outer: Some(outer),
        ..MARK
    };
    let page = Target {
        node: outer.node,
        offset: 3400,
        ..MARK
    };
    let wheel = Action::Wheel { dx: 0, dy: 87 };
    let reply = |probe: Probe, at, target| Reply::Hit {
        id: probe.id,
        result: Ok(Sample { at, target }),
    };
    for (peer, measured, correct) in [
        (edge, page, true),
        (
            edge,
            Target {
                offset: outer.offset,
                ..page
            },
            false,
        ),
        (
            edge,
            Target {
                node: [7, 8],
                ..page
            },
            false,
        ),
        (
            edge,
            Target {
                page: [7, 8],
                ..page
            },
            false,
        ),
        (
            edge,
            Target {
                focus: [7, 8],
                ..page
            },
            false,
        ),
        (
            Target {
                outer: None,
                ..edge
            },
            page,
            false,
        ),
        (Target { offset: 0, ..edge }, page, false),
        (
            Target {
                outer: Some(ScrollParent {
                    node: [1, 21],
                    ..outer
                }),
                ..edge
            },
            page,
            false,
        ),
    ] {
        let mut r = Replay::new(2, 0).unwrap();
        let start = inspect(&r.input(0, 0, action(wheel)), 0);
        let other = inspect(&r.answer(1, 0, reply(start, HERE, edge)), 1);
        assert_eq!(Probe::parse(&other.json()), Some(other));
        assert_eq!(r.answer(3, 1, reply(other, THERE, peer)), sent(wheel));
        let check = inspect(&r.tick(260), 0);
        let out = r.answer(268, 0, reply(check, HERE, measured));
        if correct {
            let align = inspect(&out, 1);
            assert_eq!(align.purpose, Purpose::AlignY);
            assert_eq!(align.expected, Some(page));
        } else {
            assert!(out.is_empty());
            assert!(r.settled());
        }
        assert_eq!(r.stopped(), None);
    }
}

#[test]
fn motion_backpressure_cannot_displace_a_button_or_amplify_a_reply() {
    let mut r = Replay::new(2, 0).unwrap();
    let s = inspect(&r.input(0, 0, action(Action::Press)), 0);
    for x in 0..1_000 {
        assert!(
            r.input(
                1,
                0,
                Gesture {
                    at: Point { x, y: x },
                    action: Action::Motion
                }
            )
            .is_empty()
        );
    }
    assert!(r.input(2, 0, action(Action::Release)).is_empty());
    let t = inspect(&r.answer(3, 0, ok(s, HERE)), 1);
    let out = r.answer(4, 1, ok(t, THERE));
    assert_eq!(&out[..2], sent(Action::Press));
    let drag = inspect(&out[2..], 0);
    assert_eq!(drag.at, Point { x: 999, y: 999 });
    let target = inspect(&r.answer(5, 0, ok(drag, drag.at)), 1);
    let moves = r.answer(6, 1, ok(target, THERE));
    assert_eq!(inspect(&moves[2..], 0).purpose, Purpose::Release);
}

#[test]
fn reject_typed_text_or_unrecognized_shortcuts() {
    for bad in [
        r#"{"Navigation":"Enter"}"#,
        r#"{"Navigation":"Paste"}"#,
        r#"{"Text":"secret"}"#,
        r#"{"Wheel":{"dx":-1,"dy":999999}}"#,
    ] {
        assert!(serde_json::from_str::<Action>(bad).is_err());
    }
}
#[test]
fn a_delayed_focus_change_after_press_never_retargets_or_duplicates_the_gesture() {
    for changed in [false, true] {
        let mut r = Replay::new(2, 0).unwrap();
        assert_eq!(
            cycle(&mut r, 0, Action::Press, Purpose::Press),
            sent(Action::Press)
        );
        let p = inspect(&r.input(10, 0, action(Action::Release)), 0);
        let t = inspect(&r.answer(12, 0, ok(p, HERE)), 1);
        assert!(
            r.answer(14, 1, Reply::stopped(t.id, Reason::Focus))
                .is_empty()
        );
        assert!(r.tick(29).is_empty());
        let again = inspect(&r.tick(30), 0);
        assert!(r.tick(31).is_empty());
        assert_ne!(again.id, p.id);
        let mut source = ok(again, HERE);
        if changed {
            sample(&mut source).target.node = [0; 2];
        }
        let commands = r.answer(32, 0, source);
        if changed {
            assert!(commands.iter().all(|i| i.command == Command::Cancel));
            assert_eq!(r.stopped().unwrap().reason, Reason::Control);
        } else {
            let target = inspect(&commands, 1);
            assert_eq!(r.answer(34, 1, ok(target, THERE)), sent(Action::Release));
        }
    }
}
#[test]
fn replacing_a_document_discards_hover_but_stops_a_queued_click() {
    let mut r = Replay::new(2, 0).unwrap();
    let hover = inspect(&r.input(0, 0, action(Action::Motion)), 0);
    assert!(r.invalidate(1, Reason::Page).is_empty());
    assert!(r.answer(1, 0, ok(hover, HERE)).is_empty());
    assert_eq!(r.stopped(), None);
    let next = inspect(&r.input(2, 0, action(Action::Motion)), 0);
    assert!(r.input(3, 0, action(Action::Press)).is_empty());
    assert!(r.invalidate(0, Reason::Layout).is_empty());
    assert_eq!(
        r.stopped(),
        Some(Stopped {
            pane: 0,
            reason: Reason::Layout
        })
    );
    assert!(r.answer(4, 0, ok(next, HERE)).is_empty());
}
#[test]
fn an_automatic_stop_waits_for_an_explicit_choice() {
    let mut r = Replay::new(2, 0).unwrap();
    let hover = inspect(&r.input(0, 0, action(Action::Motion)), 0);
    r.answer(1, 0, Reply::stopped(hover.id, Reason::Control));
    assert!(r.needs_decision());
    assert!(r.input(2, 0, action(Action::Press)).is_empty());
    assert!(r.needs_decision());
    r.separate();
    assert!(!r.needs_decision());
    assert_eq!(r.stopped().unwrap().reason, Reason::Paused);
    assert!(r.resume(1));
    assert!(r.stopped().is_none());
}
fn slide(to: Point, release: bool) -> Vec<Instruction> {
    (0..2)
        .map(|pane| Instruction {
            pane,
            command: Command::Slide {
                from: HERE,
                to,
                release,
            },
        })
        .collect()
}

#[test]
fn a_swipe_follows_the_original_scroll_region_even_after_reversing() {
    for horizontal in [false, true] {
        let mut r = Replay::new(2, 0).unwrap();
        let pan = inspect(&r.begin_swipe(0, 0, HERE, THERE, horizontal), 0);
        assert_eq!(
            pan.purpose,
            if horizontal {
                Purpose::PanX
            } else {
                Purpose::PanY
            }
        );
        // The finger has returned to the origin and lifted before the
        // follower replies. Keep the first movement so this cannot be a tap.
        for point in [Point { x: 4444, y: 12121 }, HERE] {
            assert!(
                r.input(
                    1,
                    0,
                    Gesture {
                        at: point,
                        action: Action::Motion
                    }
                )
                .is_empty()
            );
        }
        assert!(r.input(2, 0, action(Action::Release)).is_empty());
        let next = inspect(&r.answer(3, 0, ok(pan, HERE)), 1);
        assert_eq!(next.expected, Some(MARK));
        assert_eq!(
            r.answer(4, 1, ok(next, THERE)),
            [
                sent(Action::Press),
                slide(THERE, false),
                slide(HERE, false),
                slide(HERE, true),
            ]
            .concat()
        );
        assert!(!r.settled());
        assert!(r.tick(683).is_empty());
        let measure = inspect(&r.tick(684), 0);
        assert_eq!(measure.at, HERE);
        assert_eq!(measure.expected, Some(MARK));
        assert_eq!(
            measure.purpose,
            if horizontal {
                Purpose::MeasureX
            } else {
                Purpose::MeasureY
            }
        );
        let mut reply = ok(measure, HERE);
        sample(&mut reply).target.offset = 14703;
        let adjust = inspect(&r.answer(685, 0, reply), 1);
        assert_eq!(
            adjust.purpose,
            if horizontal {
                Purpose::AlignX
            } else {
                Purpose::AlignY
            }
        );
        assert_eq!(adjust.expected.unwrap().offset, 14703);
        assert!(r.answer(688, 1, ok(adjust, THERE)).is_empty());
        let verify = inspect(&r.tick(868), 0);
        // A new list under the same point has no authority over the old one.
        let mut other = ok(verify, HERE);
        sample(&mut other).target.node = [42, 0];
        assert!(r.answer(870, 0, other).is_empty());
        assert!(r.settled());
    }
}

#[test]
fn a_drag_on_a_control_still_needs_exact_press_drag_and_release_checks() {
    let mut r = Replay::new(2, 0).unwrap();
    let pan = inspect(&r.begin_swipe(0, 0, HERE, THERE, true), 0);
    let press = inspect(&r.answer(1, 0, Reply::stopped(pan.id, Reason::Control)), 0);
    assert_eq!(press.purpose, Purpose::Press);
    assert_eq!(press.at, HERE);
    assert_ne!(pan.id, press.id);
    let peer = inspect(&r.answer(2, 0, ok(press, HERE)), 1);
    let sent_down = r.answer(3, 1, ok(peer, THERE));
    assert_eq!(sent_down[..2], sent(Action::Press));
    let drag = inspect(&sent_down[2..], 0);
    assert_eq!((drag.at, drag.purpose), (THERE, Purpose::Drag));
    let peer = inspect(&r.answer(4, 0, ok(drag, THERE)), 1);
    let moved = r.answer(5, 1, ok(peer, HERE));
    assert_eq!(moved[1].command, Command::Deliver(action(Action::Motion)));
    assert_eq!(
        cycle(&mut r, 6, Action::Release, Purpose::Release),
        sent(Action::Release)
    );
    assert!(r.tick(900).is_empty());
    assert!(r.settled());
}

#[test]
fn a_refused_or_interrupted_swipe_never_generates_a_tap_or_a_scroll_correction() {
    for (pane, why) in [
        (0, Reason::Sensitive),
        (1, Reason::Control),
        (1, Reason::Layout),
    ] {
        let mut r = Replay::new(2, 0).unwrap();
        assert!(r.begin_swipe(0, 1, HERE, THERE, false).is_empty());
        let pan = inspect(&r.begin_swipe(0, 0, HERE, THERE, false), 0);
        if pane == 1 {
            inspect(&r.answer(1, 0, ok(pan, HERE)), 1);
        }
        assert!(r.input(2, 0, action(Action::Release)).is_empty());
        assert!(r.answer(3, pane, Reply::stopped(pan.id, why)).is_empty());
        assert_eq!(r.stopped(), Some(Stopped { pane, reason: why }));
        assert!(r.tick(800).is_empty());
    }
    let mut r = Replay::new(2, 0).unwrap();
    let pan = inspect(&r.begin_swipe(0, 0, HERE, THERE, false), 0);
    let next = inspect(&r.answer(1, 0, ok(pan, HERE)), 1);
    assert_eq!(
        r.answer(2, 1, ok(next, THERE)),
        [sent(Action::Press), slide(THERE, false)].concat()
    );
    assert_eq!(r.input(3, 0, action(Action::Motion)), slide(HERE, false));
    let cancelled = r.invalidate(1, Reason::Page);
    assert_eq!(cancelled.len(), 2);
    assert!(cancelled.iter().all(|i| i.command == Command::Cancel));
    assert!(r.input(4, 0, action(Action::Release)).is_empty());
    assert!(r.resume(0));
    assert!(r.tick(800).is_empty());
    assert!(r.settled());
}

#[test]
fn a_control_drag_never_aligns_the_scroller_after_release() {
    let mut r = Replay::new(2, 0).unwrap();
    cycle(&mut r, 0, Action::Press, Purpose::Press);
    cycle(&mut r, 70, Action::Motion, Purpose::Drag);
    cycle(&mut r, 110, Action::Release, Purpose::Release);
    assert!(r.settled());
    assert!(r.tick(800).is_empty());
}
#[test]
fn a_scroll_recheck_can_never_target_a_different_control_or_obstruct_a_press() {
    for cancel in ["press", "navigation", "control", "pause", "stale"] {
        let mut r = Replay::new(2, 0).unwrap();
        let wheel = Action::Wheel { dx: -25, dy: 0 };
        cycle(&mut r, 0, wheel, Purpose::ScrollX);
        let p = inspect(&r.tick(260), 0);
        let next = inspect(&r.answer(270, 0, ok(p, HERE)), 1);
        assert!(r.answer(280, 1, ok(next, THERE)).is_empty());
        match cancel {
            "press" => {
                let click = cycle(&mut r, 325, Action::Press, Purpose::Press);
                assert_eq!(click, sent(Action::Press));
            }
            "navigation" => assert!(r.invalidate(0, Reason::Page).is_empty()),
            "control" => {
                let p = inspect(&r.tick(472), 0);
                let mut elsewhere = ok(p, HERE);
                sample(&mut elsewhere).target.node = [2, 3];
                assert!(r.answer(476, 0, elsewhere).is_empty());
            }
            "pause" => {
                assert!(r.stop(0, Reason::Paused).is_empty());
                assert!(r.resume(1));
            }
            "stale" => assert!(r.tick(1500).is_empty()),
            _ => unreachable!(),
        }
        assert!(
            r.tick(if cancel == "stale" { 1550 } else { 720 })
                .is_empty()
        );
        assert_eq!(r.stopped(), None);
    }
}
#[test]
fn measurements_never_authorize_an_input() {
    let mut r = Replay::new(2, 0).unwrap();
    let m = r.viewport().unwrap();
    assert_eq!(m.purpose, Purpose::Viewport);
    let at = inspect(&r.input(2, 0, action(Action::Press)), 0);
    let mut size = Reply::parse(r#"{"id":1,"viewport":{"width":712,"height":307}}"#).unwrap();
    assert_eq!(size.id(), m.id);
    assert_ne!(size.id(), at.id);
    assert!(r.answer(3, 0, size).is_empty());
    assert_eq!(r.stopped(), None);
    assert_eq!(Reply::parse(&size.json()), Some(size));
    let Reply::Viewport { ref mut id, .. } = size else {
        panic!()
    };
    *id = at.id;
    assert!(r.answer(4, 0, size).is_empty());
    assert_eq!(
        r.stopped(),
        Some(Stopped {
            pane: 0,
            reason: Reason::Layout
        })
    );
    for s in [
        r#"{"id":1,"viewport":{"width":0,"height":480}}"#,
        r#"{"id":1,"viewport":{"width":640,"height":65536}}"#,
        r#"{"id":1,"viewport":{"width":640,"height":480,"url":"no"}}"#,
        r#"{"id":1,"viewport":{"width":640,"height":480},"result":{"Err":"Layout"}}"#,
    ] {
        assert_eq!(Reply::parse(s), None);
    }
}
#[test]
fn sample_text_checks_every_pane_before_one_fixed_insertion() {
    let mut r = Replay::new(3, 1).unwrap();
    assert!(r.sample_text(0, 0, HERE).is_empty());
    let ask = inspect(&r.sample_text(1, 1, HERE), 1);
    assert_eq!(ask.purpose, Purpose::SampleField);
    let peers = r.answer(3, 1, ok(ask, HERE));
    let follower = inspect(&peers[..1], 0);
    assert_eq!(follower.expected, Some(MARK));
    assert_eq!(follower.purpose, Purpose::SampleField);
    assert!(r.answer(4, 2, ok(follower, THERE)).is_empty());
    let commands = r.answer(6, 0, ok(follower, THERE));
    assert_eq!(commands.len(), 3);
    for (i, cmd) in commands.iter().enumerate() {
        let q = inspect(std::slice::from_ref(cmd), i);
        assert_ne!(q.id, ask.id);
        assert_eq!(q.purpose, Purpose::InsertSample);
        assert_eq!(q.at, if i == 1 { HERE } else { THERE });
        assert_eq!(q.expected, Some(MARK));
        assert!(!q.json().contains("Café"));
    }
    let apply = inspect(&commands[..1], 0);
    assert!(r.answer(7, 0, ok(ask, THERE)).is_empty());
    for i in [2, 0, 0] {
        assert!(r.answer(8, i, ok(apply, THERE)).is_empty());
    }
    assert!(!r.settled());
    assert!(r.answer(10, 1, ok(apply, HERE)).is_empty());
    assert!(r.settled());
    assert_eq!(r.stopped(), None);
    assert!(r.answer(11, 1, ok(apply, HERE)).is_empty());
}

#[test]
fn a_sample_can_never_be_retried_after_refusal_timeout_or_navigation() {
    for reason in [
        Reason::Sensitive,
        Reason::Timeout,
        Reason::Page,
        Reason::Control,
    ] {
        let mut r = Replay::new(2, 0).unwrap();
        let hover = inspect(&r.input(0, 0, action(Action::Motion)), 0);
        let ask = inspect(&r.sample_text(1, 0, HERE), 0);
        assert!(r.answer(2, 0, ok(hover, HERE)).is_empty());
        let next = inspect(&r.answer(3, 0, ok(ask, HERE)), 1);
        let commands = match reason {
            Reason::Page => r.invalidate(1, reason),
            Reason::Timeout => r.tick(800),
            Reason::Control => {
                let mut other = ok(next, THERE);
                sample(&mut other).target.node = [87, 47];
                r.answer(4, 1, other)
            }
            _ => r.answer(4, 1, Reply::stopped(next.id, reason)),
        };
        assert!(commands.is_empty());
        assert_eq!(r.stopped(), Some(Stopped { pane: 1, reason }));
        assert!(r.sample_text(801, 0, HERE).is_empty());
        assert!(r.resume(1));
        assert!(r.answer(802, 1, ok(next, THERE)).is_empty());
        assert!(r.settled());
    }
}

#[test]
fn a_late_rejection_during_sample_insertion_blocks_the_next_gesture() {
    let mut r = Replay::new(2, 0).unwrap();
    let a = inspect(&r.sample_text(0, 0, HERE), 0);
    let b = inspect(&r.answer(1, 0, ok(a, HERE)), 1);
    let commits = r.answer(2, 1, ok(b, THERE));
    let apply = inspect(&commits[..1], 0);
    assert!(r.input(3, 0, action(Action::Press)).is_empty());
    assert!(
        r.answer(4, 1, Reply::stopped(apply.id, Reason::Sensitive))
            .is_empty()
    );
    assert!(r.answer(5, 0, ok(apply, HERE)).is_empty());
    assert!(r.needs_decision());
    assert!(r.resume(0));
    assert!(r.settled());
}
#[test]
fn queued_release_gets_a_fresh_focus_check_after_the_press_reaches_all_four_views() {
    let mut r = Replay::new(4, 0).unwrap();
    let press = inspect(&r.input(0, 0, action(Action::Press)), 0);
    assert!(r.input(1, 0, action(Action::Release)).is_empty());
    let followers = r.answer(110, 0, ok(press, HERE));
    for pane in 1..=2 {
        let target = inspect(&followers[pane - 1..pane], pane);
        assert!(r.answer(151, pane, ok(target, THERE)).is_empty());
    }
    let last = inspect(&followers[2..], 3);
    let out = r.answer(160, 3, ok(last, THERE));
    assert!(out[..4].iter().all(|i| matches!(
        i.command,
        Command::Deliver(Gesture {
            action: Action::Press,
            ..
        })
    )));
    let release = inspect(&out[4..], 0);
    let original = r.answer(168, 0, ok(release, HERE));
    let stale = inspect(&original[0..1], 1);
    let late = inspect(&original[1..2], 2);
    assert!(
        r.answer(180, 1, Reply::stopped(stale.id, Reason::Focus))
            .is_empty()
    );
    assert!(r.answer(183, 2, ok(late, THERE)).is_empty());
    assert!(r.stopped().is_none());
    assert!(!r.settled());
    // The last renderer still has a live query. It can accept only
    // one at a time, even if the other panes are ready to try again.
    assert!(r.tick(196).is_empty());
    assert!(r.answer(197, 1, ok(stale, THERE)).is_empty());
    assert!(r.tick(198).is_empty());
    let slow = inspect(&original[2..3], 3);
    assert!(r.answer(199, 3, ok(slow, THERE)).is_empty());
    assert!(r.tick(214).is_empty());
    let retry = inspect(&r.tick(215), 0);
    assert_ne!(release.id, retry.id);
    let fresh = r.answer(218, 0, ok(retry, HERE));
    assert_eq!(fresh.len(), 3);
    for pane in 1..=2 {
        let test = inspect(&fresh[pane - 1..pane], pane);
        assert!(r.answer(227, pane, ok(test, THERE)).is_empty());
    }
    assert!(r.answer(231, 2, ok(late, THERE)).is_empty());
    let commands = r.answer(232, 3, ok(inspect(&fresh[2..], 3), THERE));
    assert_eq!(commands.len(), 4);
    assert!(commands.iter().all(|i| matches!(
        i.command,
        Command::Deliver(Gesture {
            action: Action::Release,
            ..
        })
    )));
    assert!(r.settled());
}

#[test]
fn focus_mismatch_cancels_the_press_on_timeout_or_interruption() {
    for interrupt in [false, true] {
        let mut r = Replay::new(2, 0).unwrap();
        assert_eq!(
            cycle(&mut r, 0, Action::Press, Purpose::Press),
            sent(Action::Press)
        );
        let drag = inspect(&r.input(103, 0, action(Action::Motion)), 0);
        let target = inspect(&r.answer(110, 0, ok(drag, HERE)), 1);
        assert!(
            r.answer(123, 1, Reply::stopped(target.id, Reason::Focus))
                .is_empty()
        );
        let (commands, reason) = if interrupt {
            (r.invalidate(1, Reason::Layout), Reason::Layout)
        } else {
            let probe = inspect(&r.tick(142), 0);
            let fresh = inspect(&r.answer(172, 0, ok(probe, HERE)), 1);
            (
                r.answer(207, 1, Reply::stopped(fresh.id, Reason::Focus)),
                Reason::Focus,
            )
        };
        assert_eq!(commands.len(), 2);
        assert!(commands.iter().all(|i| i.command == Command::Cancel));
        assert_eq!(r.stopped().unwrap().reason, reason);
        assert!(r.resume(0));
        assert!(r.tick(350).is_empty());
        assert!(r.settled());
    }
}
#[test]
fn a_focus_retry_does_not_discard_a_late_refusal() {
    for late in [Reason::Sensitive, Reason::Control, Reason::Page] {
        let mut r = Replay::new(3, 1).unwrap();
        let press = inspect(&r.input(0, 1, action(Action::Press)), 1);
        let followers = r.answer(1, 1, ok(press, HERE));
        assert!(
            r.answer(2, 0, ok(inspect(&followers[..1], 0), THERE))
                .is_empty()
        );
        assert_eq!(
            r.answer(3, 2, ok(inspect(&followers[1..], 2), THERE)).len(),
            3
        );
        let release = inspect(&r.input(4, 1, action(Action::Release)), 1);
        let checks = r.answer(5, 1, ok(release, HERE));
        let id = inspect(&checks[..1], 0).id;
        assert!(r.answer(8, 0, Reply::stopped(id, Reason::Focus)).is_empty());
        assert!(r.tick(97).is_empty());
        let cancel = r.answer(100, 2, Reply::stopped(id, late));
        assert_eq!(cancel.len(), 3);
        assert!(cancel.iter().all(|i| i.command == Command::Cancel));
        assert_eq!(
            r.stopped(),
            Some(Stopped {
                pane: 2,
                reason: late
            })
        );
    }
}

// The shell refuses a leader change while `settled()` is false. Every way
// of leaving that state must be bounded by the clock alone, or the control
// would stay inert on a page that stopped answering.
#[test]
fn an_unanswered_gesture_cannot_keep_the_replay_unsettled() {
    for (gesture, silent) in [
        (Action::Motion, 0),
        (Action::Motion, 1),
        (Action::Wheel { dx: 0, dy: 80 }, 0),
        (Action::Wheel { dx: 0, dy: 80 }, 1),
        (Action::Navigation(Key::Tab), 0),
        (Action::Navigation(Key::Tab), 1),
        (Action::Press, 0),
        (Action::Press, 1),
    ] {
        let mut r = Replay::new(2, 0).unwrap();
        let first = inspect(&r.input(0, 0, action(gesture)), 0);
        let late = if silent == 0 {
            first
        } else {
            inspect(&r.answer(1, 0, ok(first, HERE)), 1)
        };
        assert!(!r.settled(), "{gesture:?}");
        assert!(r.tick(650).is_empty());
        assert_eq!(r.stopped(), None, "{gesture:?}");
        assert!(!r.settled());
        // Nothing was delivered, so there is no button to cancel.
        assert!(r.tick(651).is_empty());
        assert_eq!(
            r.stopped(),
            Some(Stopped {
                pane: silent,
                reason: Reason::Timeout
            }),
            "{gesture:?}"
        );
        assert!(r.settled());
        assert!(r.answer(652, silent, ok(late, HERE)).is_empty());
        assert!(r.settled());
    }
}

#[test]
fn an_idle_wheel_settles_by_the_clock_even_without_a_correction() {
    let wheel = Action::Wheel { dx: 0, dy: 80 };

    // The window was hidden past the correction. Nothing is asked.
    let mut r = Replay::new(2, 0).unwrap();
    assert_eq!(cycle(&mut r, 0, wheel, Purpose::ScrollY), sent(wheel));
    assert!(!r.settled());
    assert!(r.tick(7 + 240 + 651).is_empty());
    assert!(r.settled());
    assert_eq!(r.stopped(), None);

    // The correction was asked and never answered.
    let mut r = Replay::new(2, 0).unwrap();
    assert_eq!(cycle(&mut r, 0, wheel, Purpose::ScrollY), sent(wheel));
    assert_eq!(inspect(&r.tick(250), 0).purpose, Purpose::MeasureY);
    assert!(r.tick(900).is_empty());
    assert!(!r.settled());
    assert!(r.tick(901).is_empty());
    assert_eq!(
        r.stopped(),
        Some(Stopped {
            pane: 0,
            reason: Reason::Timeout
        })
    );
    assert!(r.settled());
}

#[test]
fn only_a_held_button_keeps_the_replay_unsettled_without_a_deadline() {
    let mut r = Replay::new(2, 0).unwrap();
    assert_eq!(
        cycle(&mut r, 0, Action::Press, Purpose::Press),
        sent(Action::Press)
    );
    // The shell tracks the physical button and must cancel on its own.
    assert!(r.tick(100_000).is_empty());
    assert_eq!(r.stopped(), None);
    assert!(!r.settled());
    assert_eq!(
        cycle(&mut r, 100_000, Action::Release, Purpose::Release),
        sent(Action::Release)
    );
    assert!(r.settled());
    assert_eq!(r.stopped(), None);
}
