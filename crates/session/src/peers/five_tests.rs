use super::{five, wait_for};
use crate::{Action, DropTarget, LabError, Layout, Session};
use mellow_model::{Adapter, Blocking, Engine, Requirements, resolve};
use std::{collections::BTreeSet, sync::Arc};

fn titles(session: &Session) -> Vec<(String, String)> {
    session
        .sidebar()
        .rows
        .into_iter()
        .map(|row| (row.id, row.title))
        .collect()
}

fn order(session: &Session) -> Vec<String> {
    session
        .sidebar()
        .rows
        .into_iter()
        .map(|row| row.id)
        .collect()
}

fn agree(peers: &[Arc<Session>]) {
    let first = titles(&peers[0]);
    let sequence = peers[0].sidebar().sequence;
    for peer in peers {
        let side = peer.sidebar();
        assert_eq!(titles(peer), first);
        assert_eq!(side.sequence, sequence);
        assert_eq!(side.conflicts, 0);
        assert!(side.connected);
        assert_eq!(side.pending, 0);
    }
}

fn settle(peers: &[Arc<Session>], what: &str, ready: impl Fn() -> bool) {
    wait_for(what, || {
        ready()
            && peers.iter().all(|peer| {
                let side = peer.sidebar();
                side.connected && side.pending == 0
            })
            && peers
                .windows(2)
                .all(|pair| pair[0].sidebar().sequence == pair[1].sidebar().sequence)
    });
}

fn saved_title(session: &Session, title: &str) -> bool {
    session
        .saved_tabs(String::new())
        .iter()
        .any(|tab| tab.title == title)
}

fn handoff(watchers: &[Arc<Session>], anchor: &str, url: &str, name: &str) -> String {
    let [fold, linux, macos, windows, ..] = watchers else {
        unreachable!()
    };
    let tab = fold.open_url(String::new(), url.into()).unwrap();
    settle(watchers, "the opened tab", || {
        watchers
            .iter()
            .all(|peer| peer.current_visit(tab.id.clone()).is_some())
    });
    linux
        .perform(Action::MoveUp, tab.id.clone(), String::new())
        .unwrap();
    settle(watchers, "the moved tab", || {
        watchers.iter().all(|peer| {
            order(peer)
                .windows(2)
                .any(|pair| pair[0] == tab.id && pair[1] == anchor)
        })
    });
    macos
        .perform(Action::Rename, tab.id.clone(), name.into())
        .unwrap();
    settle(watchers, "the renamed tab", || {
        watchers.iter().all(|peer| {
            peer.sidebar()
                .rows
                .iter()
                .any(|row| row.id == tab.id && row.title == name)
        })
    });
    windows.close_tab(tab.id.clone()).unwrap();
    settle(watchers, "the closed tab", || {
        watchers
            .iter()
            .all(|peer| peer.current_visit(tab.id.clone()).is_none())
    });
    tab.id
}

#[test]
fn five_peers_hand_off_one_tab_then_catch_an_offline_unrelated_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, online) = five(dir.path());
    let [fold, _, _, windows, ios] = &online;
    let other = fold
        .open_url(String::new(), "https://other.test/".into())
        .unwrap();
    settle(&online, "the anchor tab", || {
        online
            .iter()
            .all(|peer| peer.current_visit(other.id.clone()).is_some())
    });

    let first = handoff(&online, &other.id, "https://handoff.test/", "Lake walk");
    agree(&online);
    for peer in [windows, ios, fold] {
        assert!(saved_title(peer, "Lake walk"));
    }
    let restored = ios.reopen(String::new()).unwrap();
    assert_ne!(restored.id, first);
    settle(&online, "the restored tab", || {
        online
            .iter()
            .all(|peer| peer.current_visit(restored.id.clone()).is_some())
    });
    agree(&online);
    assert_eq!(
        ios.sidebar()
            .rows
            .iter()
            .find(|row| row.id == restored.id)
            .unwrap()
            .title,
        "Lake walk"
    );
    windows.close_tab(restored.id.clone()).unwrap();
    settle(&online, "the second close", || {
        online
            .iter()
            .all(|peer| peer.current_visit(restored.id.clone()).is_none())
    });

    ios.set_online(false);
    wait_for("iOS to go offline", || !ios.sidebar().connected);
    ios.perform(Action::Rename, other.id.clone(), "Offline note".into())
        .unwrap();
    assert!(
        ios.sidebar()
            .rows
            .iter()
            .any(|row| row.id == other.id && row.title == "Offline note")
    );
    let missed = handoff(
        &online[..4],
        &other.id,
        "https://handoff-two.test/",
        "Morning walk",
    );
    assert!(ios.current_visit(missed.clone()).is_none());
    assert!(
        fold.sidebar()
            .rows
            .iter()
            .all(|row| row.title != "Offline note")
    );
    ios.set_online(true);
    settle(&online, "iOS to catch up", || {
        ios.sidebar().connected
            && online.iter().all(|peer| {
                peer.sidebar()
                    .rows
                    .iter()
                    .any(|row| row.id == other.id && row.title == "Offline note")
                    && peer.current_visit(missed.clone()).is_none()
            })
    });
    agree(&online);
    assert!(saved_title(windows, "Morning walk"));
    assert!(saved_title(fold, "Morning walk"));
    let back = windows.reopen(String::new()).unwrap();
    settle(&online, "the missed close restored", || {
        online
            .iter()
            .all(|peer| peer.current_visit(back.id.clone()).is_some())
    });
    agree(&online);
    assert_eq!(
        fold.sidebar()
            .rows
            .iter()
            .find(|row| row.id == back.id)
            .unwrap()
            .title,
        "Morning walk"
    );
    assert!(
        ios.sidebar()
            .rows
            .iter()
            .any(|row| row.id == other.id && row.title == "Offline note")
    );
    task.abort();
}

fn report_row(report: &str, revision: u64) -> Vec<&str> {
    report
        .lines()
        .find(|line| line.starts_with(&format!("{revision}\t")))
        .unwrap_or_else(|| panic!("missing revision {revision} in {report}"))
        .split('\t')
        .collect()
}

fn viewers(times: &str) -> BTreeSet<usize> {
    times
        .split(", ")
        .filter(|part| *part != "—")
        .map(|part| {
            part.trim_start_matches('V')
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect()
}

fn draw(peer: &Session, revision: u64) {
    wait_for("a draw ticket", || {
        peer.sidebar().sequence == revision
            && peer.sidebar().pending == 0
            && peer
                .sidebar_mark(revision)
                .is_some_and(|mark| mark.ticket.is_some())
    });
    let mark = peer.sidebar_mark(revision).unwrap();
    peer.sidebar_drawn(mark.revision, mark.ticket.unwrap());
}

#[test]
fn timing_report_keeps_a_rejoined_viewer_on_the_same_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, online) = five(dir.path());
    let [author, linux, macos, windows, ios] = &online;
    for peer in &online {
        peer.set_sidebar_check(true);
    }
    wait_for("five checks", || {
        online.iter().all(|peer| peer.sidebar_mark(0).is_some())
    });

    let start = author.sidebar().sequence;
    let tab = author
        .perform(Action::NewTab, String::new(), "One".into())
        .unwrap();
    settle(&online, "the first edit", || {
        online
            .iter()
            .all(|peer| peer.sidebar().sequence == start + 1)
    });
    let first = author.sidebar().sequence;
    for peer in [linux, macos, windows, ios] {
        draw(peer, first);
    }
    wait_for("four first replies", || {
        author
            .sidebar_check()
            .unwrap()
            .result
            .contains("4 of 4 replied")
    });

    author
        .perform(Action::Rename, tab.clone(), "Two".into())
        .unwrap();
    settle(&online, "the missed edit", || {
        online
            .iter()
            .all(|peer| peer.sidebar().sequence == first + 1)
    });
    let missed = author.sidebar().sequence;
    for peer in [linux, macos, windows] {
        draw(peer, missed);
    }
    wait_for("three missed replies", || {
        author
            .sidebar_check()
            .unwrap()
            .result
            .contains("3 of 4 replied")
    });
    let stale = ios.sidebar_mark(missed).unwrap().ticket.unwrap();

    ios.set_sidebar_check(false);
    assert!(!ios.sidebar_check().unwrap().active);
    ios.set_sidebar_check(true);
    wait_for("iOS to rejoin the check", || {
        ios.sidebar_check().is_some_and(|check| check.active) && ios.sidebar_mark(missed).is_some()
    });
    assert!(ios.sidebar_mark(missed).unwrap().ticket.is_none());
    ios.sidebar_drawn(missed, stale);

    author.perform(Action::Rename, tab, "Three".into()).unwrap();
    settle(&online, "the edit after rejoin", || {
        online
            .iter()
            .all(|peer| peer.sidebar().sequence == missed + 1)
    });
    let later = author.sidebar().sequence;
    for peer in [linux, macos, windows, ios] {
        draw(peer, later);
    }
    wait_for("four replies after rejoin", || {
        author
            .sidebar_check()
            .unwrap()
            .result
            .contains("4 of 4 replied")
    });

    let report = author.sidebar_report().unwrap();
    let complete = report_row(&report, first);
    let gap = report_row(&report, missed);
    let rejoined = report_row(&report, later);
    assert_eq!(complete[1], "4");
    assert_eq!(complete[4], "4");
    assert_eq!(complete[5], "0");
    assert_eq!(gap[1], "3");
    assert_eq!(gap[2], "—");
    assert_eq!(gap[4], "4");
    assert_eq!(gap[5], "1");
    assert_eq!(rejoined[1], "4");
    assert_eq!(rejoined[4], "4");
    assert_eq!(rejoined[5], "0");
    let before = viewers(complete[3]);
    let during = viewers(gap[3]);
    let after = viewers(rejoined[3]);
    assert_eq!(before.len(), 4);
    assert_eq!(during.len(), 3);
    assert_eq!(after, before);
    let missing: Vec<_> = before.difference(&during).copied().collect();
    assert_eq!(missing.len(), 1);
    assert!(after.contains(&missing[0]));
    assert!(!during.contains(&missing[0]));
    task.abort();
}

/// Everything two devices must agree on for a row, including the edit that
/// last placed it and the one that set its address.
fn placed(session: &Session) -> Vec<[String; 5]> {
    session
        .sidebar()
        .rows
        .into_iter()
        .map(|row| {
            [
                row.id,
                row.title,
                row.url,
                row.position_id,
                row.navigation_id,
            ]
        })
        .collect()
}

/// Pane geometry with each tab named by its row in the sidebar, so a split
/// can be compared with its restored copy under new tab IDs.
fn shape(session: &Session, tab: &str) -> Vec<String> {
    let rows = order(session);
    let layout = session.layout(tab.into()).unwrap();
    let panes = layout.panes.iter().map(|pane| {
        let row = rows.iter().position(|id| *id == pane.tab).unwrap();
        format!(
            "{row} {} {} {} {}",
            pane.left, pane.top, pane.width, pane.height
        )
    });
    let dividers = layout
        .dividers
        .iter()
        .map(|divider| format!("{} {}", divider.first_percent, divider.vertical));
    panes.chain(dividers).collect()
}

/// Fold closes a whole split while iOS is away. Linux and Windows both go
/// offline and undo that close, then return one at a time. iOS returns last,
/// with an edit of its own, and replays the close and both undos together.
fn two_offline_undos_of_a_closed_split(linux_first: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, online) = five(dir.path());
    let [fold, linux, macos, windows, ios] = &online;
    let old: [String; 5] = std::array::from_fn(|n| {
        fold.open_url(String::new(), format!("https://undo{n}.test/"))
            .unwrap()
            .id
    });
    fold.perform(Action::Rename, old[2].clone(), "Lake walk".into())
        .unwrap();
    // Rows 1 to 3 share a nested split. Rows 0 and 4 stay open around it.
    fold.split_tabs(old[1].clone(), old[2].clone(), false)
        .unwrap();
    fold.split_tabs(old[2].clone(), old[3].clone(), true)
        .unwrap();
    for (divider, percent, stacked) in [(0, 63, false), (1, 30, true)] {
        let grid = fold.layout(old[1].clone()).unwrap();
        fold.set_divider(
            grid.grid_id,
            grid.revision,
            grid.dividers[divider].id.clone(),
            percent,
            stacked,
        )
        .unwrap();
    }
    let ready = fold.layout(old[1].clone()).unwrap();
    settle(&online, "the resized split", || {
        online.iter().all(|peer| {
            peer.layout(old[1].clone())
                .is_some_and(|grid| grid.revision == ready.revision)
        })
    });
    agree(&online);
    assert_eq!(order(fold), old);
    let before = shape(fold, &old[1]);
    let titles_before: Vec<_> = titles(fold).into_iter().map(|(_, title)| title).collect();

    ios.set_online(false);
    wait_for("iOS to go offline", || !ios.sidebar().connected);
    ios.perform(Action::Rename, old[4].clone(), "Late note".into())
        .unwrap();

    let picks = fold.sidebar().rows[1..4].iter().map(Into::into).collect();
    let review = fold.review_close(String::new(), picks).unwrap();
    fold.close_selected(review).unwrap();
    settle(&online[..4], "the shared close", || {
        online[..4]
            .iter()
            .all(|peer| peer.saved_tabs(String::new()).len() == 3)
    });
    let anchors = [old[0].clone(), old[4].clone()];
    for peer in &online[..4] {
        assert_eq!(order(peer), anchors);
    }
    assert_eq!(order(ios), old);
    assert_eq!(shape(ios, &old[1]), before);

    for peer in [linux, windows] {
        peer.set_online(false);
    }
    wait_for("both undoing devices to go offline", || {
        !linux.sidebar().connected && !windows.sidebar().connected
    });
    linux.reopen(String::new()).unwrap();
    windows.reopen(String::new()).unwrap();
    // Neither device has seen the other's undo, yet both chose the same IDs.
    let restored = order(linux);
    assert_eq!(order(windows), restored);
    assert_eq!(restored.len(), 5);
    assert_eq!(restored[0], old[0]);
    assert_eq!(restored[4], old[4]);
    assert!(restored[1..4].iter().all(|id| !old.contains(id)));
    let (first, second) = if linux_first {
        (linux, windows)
    } else {
        (windows, linux)
    };
    let winner = first.layout(restored[1].clone()).unwrap();
    let loser = second.layout(restored[1].clone()).unwrap();
    assert_eq!(winner.grid_id, loser.grid_id);
    assert_ne!(winner.grid_id, ready.grid_id);
    assert_ne!(winner.revision, loser.revision);
    for peer in [linux, windows] {
        assert!(peer.sidebar().pending > 0);
        assert_eq!(shape(peer, &restored[1]), before);
    }
    for peer in [fold, macos] {
        assert_eq!(order(peer), anchors);
    }

    let whole = |peers: &[Arc<Session>]| {
        agree(peers);
        let rows = placed(&peers[0]);
        for peer in peers {
            assert_eq!(order(peer), restored);
            assert_eq!(placed(peer), rows);
            assert_eq!(shape(peer, &restored[1]), before);
            let grid = peer.layout(restored[1].clone()).unwrap();
            assert_eq!(grid.grid_id, winner.grid_id);
            // The relay accepted this undo first. The other one is a repeat.
            assert_eq!(grid.revision, winner.revision);
            for id in &old[1..4] {
                assert!(peer.current_visit(id.clone()).is_none());
            }
            assert!(peer.saved_tabs(String::new()).is_empty());
            assert!(peer.edit_reviews(String::new()).is_empty());
        }
    };
    let mut present = vec![fold.clone(), macos.clone()];
    for (peer, what) in [(first, "the first undo"), (second, "the second undo")] {
        peer.set_online(true);
        present.push(peer.clone());
        settle(&present, what, || true);
        whole(&present);
    }
    assert_eq!(order(ios), old);
    ios.set_online(true);
    settle(&online, "iOS to catch up", || true);
    whole(&online);
    let mut expected = titles_before;
    expected[4] = "Late note".into();
    for peer in &online {
        let shown: Vec<_> = titles(peer).into_iter().map(|(_, title)| title).collect();
        assert_eq!(shown, expected);
    }

    // The undo is spent everywhere, so another press cannot add a copy.
    let sequence = fold.sidebar().sequence;
    for peer in &online {
        assert!(matches!(
            peer.reopen(String::new()),
            Err(LabError::NoClosed)
        ));
        assert_eq!(peer.sidebar().pending, 0);
        assert_eq!(peer.sidebar().sequence, sequence);
    }
    task.abort();
}

#[test]
fn two_offline_undos_restore_a_closed_split_once_when_linux_returns_first() {
    two_offline_undos_of_a_closed_split(true);
}

#[test]
fn two_offline_undos_restore_a_closed_split_once_when_windows_returns_first() {
    two_offline_undos_of_a_closed_split(false);
}

fn two_offline_swaps_of_the_same_split(linux_first: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, peers) = five(dir.path());
    let [fold, linux, macos, windows, ios] = &peers;
    let [map, notes, table] = ["Map", "Notes", "Table"].map(|name| {
        let tab = fold
            .open_url(String::new(), format!("https://swap.test/{name}"))
            .unwrap();
        fold.perform(Action::Rename, tab.id.clone(), name.into())
            .unwrap();
        tab.id
    });
    fold.split_tabs(map.clone(), notes.clone(), false).unwrap();
    fold.split_tabs(notes.clone(), table.clone(), true).unwrap();
    let initial = fold.layout(map.clone()).unwrap();
    let at_revision = |peer: &Session, revision: &str| {
        peer.layout(map.clone())
            .is_some_and(|layout| layout.revision == revision)
    };
    settle(&peers, "the shared split", || {
        peers
            .iter()
            .all(|peer| at_revision(peer, &initial.revision))
    });
    agree(&peers);
    let start = fold.sidebar().sequence;

    for peer in [linux, windows, ios] {
        peer.set_online(false);
    }
    wait_for("the two editors and iOS to go offline", || {
        [linux, windows, ios]
            .iter()
            .all(|peer| !peer.sidebar().connected)
    });
    let swap = |peer: &Session, tab: &str| {
        peer.swap_pane(
            initial.grid_id.clone(),
            initial.revision.clone(),
            tab.into(),
        )
        .unwrap();
        assert_eq!(peer.sidebar().pending, 1);
        peer.layout(map.clone()).unwrap()
    };
    let linux_swap = swap(linux, &map);
    let windows_swap = swap(windows, &notes);
    assert_ne!(linux_swap.revision, windows_swap.revision);
    let tabs = |layout: &Layout| -> Vec<String> {
        layout.panes.iter().map(|pane| pane.tab.clone()).collect()
    };
    assert_eq!(
        tabs(&linux_swap),
        [notes.clone(), map.clone(), table.clone()]
    );
    assert_eq!(
        tabs(&windows_swap),
        [map.clone(), table.clone(), notes.clone()]
    );
    assert!(at_revision(fold, &initial.revision));

    let linux_edit = (linux, &linux_swap, "3 panes · Notes · Map · Table");
    let windows_edit = (windows, &windows_swap, "3 panes · Map · Table · Notes");
    let ((first, winning, current), (second, losing, mine)) = if linux_first {
        (linux_edit, windows_edit)
    } else {
        (windows_edit, linux_edit)
    };
    let slots = |layout: &Layout| -> Vec<_> {
        layout
            .panes
            .iter()
            .chain(&layout.dividers)
            .map(|r| {
                (
                    r.id.clone(),
                    r.left,
                    r.top,
                    r.width,
                    r.height,
                    r.vertical,
                    r.first_percent,
                )
            })
            .collect()
    };
    let assert_layout = |peer: &Session, expected: &Layout| {
        let layout = peer.layout(map.clone()).unwrap();
        assert_eq!(layout.grid_id, initial.grid_id);
        assert_eq!(tabs(&layout), tabs(expected));
        assert_eq!(slots(&layout), slots(&initial));
    };

    first.set_online(true);
    let present = [fold.clone(), macos.clone(), first.clone()];
    settle(&present, "the first swap to be accepted", || {
        present.iter().all(|peer| {
            peer.sidebar().sequence == start + 1 && at_revision(peer, &winning.revision)
        })
    });
    agree(&present);
    assert!(at_revision(second, &losing.revision));

    second.set_online(true);
    let present = [fold.clone(), macos.clone(), first.clone(), second.clone()];
    settle(&present, "both swaps to reach the log", || {
        present
            .iter()
            .all(|peer| peer.sidebar().sequence == start + 2)
    });
    assert!(at_revision(ios, &initial.revision));
    ios.set_online(true);
    settle(&peers, "iOS to catch up with both swaps", || {
        peers
            .iter()
            .all(|peer| peer.sidebar().sequence == start + 2)
    });
    for peer in &peers {
        assert!(at_revision(peer, &winning.revision));
        assert_layout(peer, winning);
        let reviews = peer.edit_reviews(String::new());
        if Arc::ptr_eq(peer, second) {
            assert_eq!(peer.sidebar().conflicts, 1);
            let [review] = reviews.as_slice() else {
                panic!("expected one split review, got {reviews:?}");
            };
            assert_eq!(review.token, losing.revision);
            assert_eq!(review.kind, "Split layout");
            assert_eq!(review.blocked, None);
            assert_eq!(review.current.lines().next(), Some(current));
            assert_eq!(review.mine.lines().next(), Some(mine));
        } else {
            assert_eq!(peer.sidebar().conflicts, 0);
            assert!(reviews.is_empty());
        }
    }

    let review = second.edit_reviews(String::new()).remove(0);
    second.resolve_edit(review, true).unwrap();
    let applied = second.layout(map.clone()).unwrap();
    assert_ne!(applied.revision, losing.revision);
    settle(&peers, "the reviewed swap to be applied", || {
        peers.iter().all(|peer| {
            peer.sidebar().sequence == start + 3 && at_revision(peer, &applied.revision)
        })
    });
    for peer in &peers {
        assert_layout(peer, losing);
        assert!(peer.edit_reviews(String::new()).is_empty());
    }
    task.abort();
}

#[test]
fn two_offline_swaps_converge_when_linux_returns_first() {
    two_offline_swaps_of_the_same_split(true);
}

#[test]
fn two_offline_swaps_converge_when_windows_returns_first() {
    two_offline_swaps_of_the_same_split(false);
}

/// A stand-in for the engines each device could offer, in fallback order.
/// Fold and Windows lack WebKit. iOS has nothing else.
const INSTALLED: [&[Engine]; 5] = [
    &[Engine::Chromium, Engine::Gecko],
    &[Engine::Chromium, Engine::Gecko, Engine::WebKit],
    &[Engine::Chromium, Engine::Gecko, Engine::WebKit],
    &[Engine::Chromium, Engine::Gecko],
    &[Engine::WebKit],
];

/// The engine this device would run for the saved choice on a tab.
fn runs(peer: &Session, installed: &[Engine], tab: &str) -> Engine {
    let visit = peer.current_visit(tab.into()).unwrap();
    let saved = peer
        .engine_for_visit(visit.id, visit.navigation_id)
        .unwrap();
    let requested = match saved.as_str() {
        "Gecko" => Some(Engine::Gecko),
        "Chromium" => Some(Engine::Chromium),
        "WebKit" => Some(Engine::WebKit),
        "Inherit" => None,
        other => panic!("unknown engine {other}"),
    };
    let available: Vec<_> = installed
        .iter()
        .map(|&engine| Adapter {
            engine,
            isolated: true,
            blocker: Blocking::BuiltIn,
            isolated_extensions: false,
        })
        .collect();
    resolve(requested, &available, Requirements::default())
        .unwrap()
        .engine
}

/// The saved override on a tab, and the engine its device would request.
fn choice(peer: &Session, space: &str, tab: &str) -> Option<[String; 2]> {
    peer.workspace(space.into())
        .rows
        .into_iter()
        .find(|row| row.id == tab)
        .map(|row| [row.tab_engine, row.requested])
}

fn defaults(peer: &Session) -> (String, Vec<(String, String)>) {
    let side = peer.sidebar();
    let spaces = side
        .spaces
        .into_iter()
        .map(|space| (space.id, space.engine))
        .collect();
    (side.global_engine, spaces)
}

/// Linux moves the tab, Fold changes its address, Windows closes it and macOS
/// reopens it. Calls `step` with the current tab ID after each edit that
/// leaves the tab open.
fn pass_around(
    watchers: &[Arc<Session>],
    tab: &str,
    space: &str,
    url: &str,
    step: impl Fn(&str),
) -> String {
    let [fold, linux, macos, windows, ..] = watchers else {
        unreachable!()
    };
    linux
        .relocate(tab.into(), DropTarget::Space, space.into())
        .unwrap();
    settle(watchers, "the tab in its new Space", || {
        watchers
            .iter()
            .all(|peer| choice(peer, space, tab).is_some())
    });
    step(tab);
    let visit = fold.current_visit(tab.into()).unwrap();
    fold.navigate(visit.id, visit.navigation_id, url.into())
        .unwrap();
    settle(watchers, "the new address", || {
        watchers.iter().all(|peer| {
            peer.current_visit(tab.into())
                .is_some_and(|visit| visit.url == url)
        })
    });
    step(tab);
    windows.close_tab(tab.into()).unwrap();
    settle(watchers, "the closed tab", || {
        watchers
            .iter()
            .all(|peer| peer.current_visit(tab.into()).is_none())
    });
    let restored = macos.reopen(space.into()).unwrap();
    assert_ne!(restored.id, tab);
    assert_eq!(restored.url, url);
    settle(watchers, "the reopened tab", || {
        watchers
            .iter()
            .all(|peer| choice(peer, space, &restored.id).is_some())
    });
    step(&restored.id);
    restored.id
}

/// iOS can only run WebKit. The Gecko choice it cannot honor must outlive its
/// fallback, and so must every choice the other devices make while it is away.
#[test]
fn a_local_engine_fallback_never_replaces_the_shared_choice() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, online) = five(dir.path());
    let [fold, _, macos, _, ios] = &online;
    let home = fold.sidebar().space_id;
    let pier = fold.create_space("Pier".into()).unwrap();
    let edit = |action, target: &str, engine: &str| {
        fold.perform(action, target.into(), engine.into()).unwrap();
    };
    edit(Action::GlobalEngine, "", "Chromium");
    edit(Action::SpaceEngine, &pier, "WebKit");
    let open = |url: &str| fold.open_url(String::new(), url.into()).unwrap().id;
    let trail = open("https://trail.test/start");
    let map = open("https://map.test/");
    let plain = open("https://plain.test/");
    edit(Action::TabEngine, &trail, "Gecko");
    edit(Action::TabEngine, &map, "WebKit");
    settle(&online, "the engine choices", || {
        online.iter().all(|peer| {
            choice(peer, &home, &trail).is_some_and(|saved| saved[0] == "Gecko")
                && choice(peer, &home, &map).is_some_and(|saved| saved[0] == "WebKit")
        })
    });
    let saved_defaults = defaults(fold);
    assert_eq!(saved_defaults.0, "Chromium");
    assert!(saved_defaults.1.contains(&(pier.clone(), "WebKit".into())));

    let intact = |devices: std::ops::Range<usize>, space: &str, tab: &str, map_engine: Engine| {
        let map_name = format!("{map_engine:?}");
        for (peer, installed) in online
            .iter()
            .zip(INSTALLED)
            .take(devices.end)
            .skip(devices.start)
        {
            let or_first = |engine: Engine| {
                if installed.contains(&engine) {
                    engine
                } else {
                    installed[0]
                }
            };
            assert_eq!(runs(peer, installed, tab), or_first(Engine::Gecko));
            assert_eq!(runs(peer, installed, &map), or_first(map_engine));
            assert_eq!(runs(peer, installed, &plain), or_first(Engine::Chromium));
            assert_eq!(
                choice(peer, space, tab).unwrap(),
                ["Gecko", "Gecko"].map(String::from)
            );
            assert_eq!(
                choice(peer, &home, &map).unwrap(),
                [map_name.clone(), map_name.clone()]
            );
            assert_eq!(
                choice(peer, &home, &plain).unwrap(),
                ["Inherit", "Chromium"].map(String::from)
            );
            assert_eq!(defaults(peer), saved_defaults);
        }
    };
    intact(0..5, &home, &trail, Engine::WebKit);

    // The fallback page on iOS reports a title after every remote edit. That
    // is the only thing it may write to the shared tab.
    let moved = pass_around(&online, &trail, &pier, "https://trail.test/lake", |tab| {
        intact(0..5, &pier, tab, Engine::WebKit);
        let visit = ios.current_visit(tab.into()).unwrap();
        let title = format!("WebKit page {}", ios.sidebar().sequence);
        assert!(
            ios.describe(visit.id, visit.navigation_id, title.clone())
                .unwrap()
        );
        settle(&online, "the title from iOS", || {
            online.iter().all(|peer| {
                peer.workspace(pier.clone())
                    .rows
                    .iter()
                    .any(|row| row.id == tab && row.title == title)
            })
        });
        intact(0..5, &pier, tab, Engine::WebKit);
    });
    agree(&online);

    ios.set_online(false);
    wait_for("iOS to go offline", || !ios.sidebar().connected);
    intact(0..5, &pier, &moved, Engine::WebKit);
    assert_eq!(ios.sidebar().pending, 0);
    let visit = ios.current_visit(map.clone()).unwrap();
    assert!(
        ios.describe(visit.id, visit.navigation_id, "Offline map".into())
            .unwrap()
    );
    assert_eq!(ios.sidebar().pending, 1);

    let present = &online[..4];
    // The queued title comes from a page iOS opened under the old choice.
    macos
        .perform(Action::TabEngine, map.clone(), "Gecko".into())
        .unwrap();
    settle(present, "the new choice for the map", || {
        present
            .iter()
            .all(|peer| choice(peer, &home, &map).is_some_and(|saved| saved[0] == "Gecko"))
    });
    let back = pass_around(present, &moved, &home, "https://trail.test/ridge", |tab| {
        intact(0..4, &home, tab, Engine::Gecko);
    });
    // iOS still works from what it last saw, and has only its title to send.
    intact(4..5, &pier, &moved, Engine::WebKit);
    assert!(ios.current_visit(back.clone()).is_none());
    assert_eq!(ios.sidebar().pending, 1);

    ios.set_online(true);
    settle(&online, "iOS to catch up", || {
        online.iter().all(|peer| {
            peer.current_visit(back.clone()).is_some()
                && titles(peer).contains(&(map.clone(), "Offline map".into()))
        })
    });
    agree(&online);
    intact(0..5, &home, &back, Engine::Gecko);
    for peer in &online {
        assert!(peer.current_visit(moved.clone()).is_none());
        for space in [&home, &pier] {
            assert!(peer.edit_reviews(space.clone()).is_empty());
        }
    }
    task.abort();
}
