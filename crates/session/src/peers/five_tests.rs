use super::{five, wait_for};
use crate::{Action, LabError, Session};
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
