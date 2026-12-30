use crate::{
    Session,
    layout::Layout,
    peers::{paired, wait_for},
};

fn tabs<const N: usize>(s: &Session) -> [String; N] {
    std::array::from_fn(|n| {
        s.open_url(String::new(), format!("https://pane{n}.test/"))
            .unwrap()
            .id
    })
}

fn order(s: &Session) -> Vec<String> {
    s.sidebar().rows.into_iter().map(|row| row.id).collect()
}

fn resize(s: &Session, tab: &str, divider: usize, percent: u8, stacked: bool) {
    let l = s.layout(tab.into()).unwrap();
    let id = l.dividers[divider].id.clone();
    s.set_divider(l.grid_id, l.revision, id, percent, stacked)
        .unwrap();
}

/// Where each pane is and which tab it shows, with `old` read as `new`.
fn shape(l: &Layout, old: &str, new: &str) -> Vec<String> {
    let panes = l.panes.iter().map(|p| {
        let tab = if p.tab == old { new } else { &p.tab };
        format!("{tab} {} {} {} {}", p.left, p.top, p.width, p.height)
    });
    let dividers = l
        .dividers
        .iter()
        .map(|d| format!("{} {}", d.first_percent, d.vertical));
    panes.chain(dividers).collect()
}

fn ids(l: &Layout, skip: &str) -> Vec<String> {
    l.panes
        .iter()
        .filter(|p| p.tab != skip)
        .map(|p| p.id.clone())
        .collect()
}

#[test]
fn undo_returns_a_tab_to_its_pane_of_three_after_a_lock_and_restart() {
    let d = tempfile::tempdir().unwrap();
    let open = || Session::desktop(d.path(), None).unwrap();
    let s = open();
    let [a, b, c] = tabs(&s);
    s.split_tabs(a.clone(), b.clone(), false).unwrap();
    s.split_tabs(b.clone(), c.clone(), true).unwrap();
    resize(&s, &a, 0, 65, false);
    resize(&s, &a, 1, 30, true);
    let before = s.layout(a.clone()).unwrap();
    let listed = order(&s);
    s.close_tab(b.clone()).unwrap();
    let left = s.layout(a.clone()).unwrap();
    assert_eq!(left.panes.len(), 2);
    drop(s);
    let s = open();
    s.lock().unwrap();
    assert!(s.reopen(String::new()).is_err());
    s.unlock().unwrap();
    let back = s.reopen(String::new()).unwrap();
    assert_ne!(back.id, b);
    let after = s.layout(a.clone()).unwrap();
    assert_eq!(after.grid_id, before.grid_id);
    assert_eq!(shape(&after, &back.id, &b), shape(&before, "", ""));
    // The panes and the divider that stayed keep their IDs. Only the pane
    // that closed and the divider that collapsed with it are new.
    assert_eq!(ids(&after, &back.id), ids(&left, ""));
    assert_eq!(ids(&after, &back.id), ids(&before, &b));
    assert_eq!(after.dividers[0].id, before.dividers[0].id);
    assert_ne!(after.dividers[1].id, before.dividers[1].id);
    assert_eq!(order(&s), [a.clone(), back.id, c.clone()]);
    assert_eq!(listed, [a, b, c]);
    assert!(s.reopen(String::new()).is_err());
    assert_eq!(s.sidebar().rows.len(), 3);
    assert_eq!(s.sidebar().conflicts, 0);
}

#[test]
fn undo_rebuilds_a_pair_that_ended_with_its_tab() {
    let d = tempfile::tempdir().unwrap();
    let s = Session::desktop(d.path(), None).unwrap();
    let [a, b, other] = tabs(&s);
    s.split_tabs(a.clone(), b.clone(), true).unwrap();
    resize(&s, &a, 0, 35, true);
    let before = s.layout(a.clone()).unwrap();
    s.close_tab(b.clone()).unwrap();
    assert!(s.layout(a.clone()).is_none());
    let back = s.reopen(String::new()).unwrap();
    let after = s.layout(a.clone()).unwrap();
    // The old grid ended with the close, and its ID never returns.
    assert_ne!(after.grid_id, before.grid_id);
    assert_eq!(shape(&after, &back.id, &b), shape(&before, "", ""));
    assert_eq!(ids(&after, &back.id), ids(&before, &b));
    assert_eq!(order(&s), [a.clone(), back.id.clone(), other.clone()]);
    assert!(s.reopen(String::new()).is_err());
    // A second round starts from the restored tab and gets its own IDs.
    s.close_tab(back.id.clone()).unwrap();
    let again = s.reopen(String::new()).unwrap();
    let last = s.layout(a.clone()).unwrap();
    assert_ne!(last.grid_id, after.grid_id);
    assert_eq!(shape(&last, &again.id, &b), shape(&before, "", ""));
    assert_eq!(ids(&last, &again.id), ids(&before, &b));
    assert_eq!(order(&s), [a.clone(), again.id, other.clone()]);
    assert!(s.layout(other).is_none());
    assert_eq!(s.sidebar().conflicts, 0);
}

#[test]
fn a_changed_split_gets_the_tab_back_without_a_pane() {
    let d = tempfile::tempdir().unwrap();
    let s = Session::desktop(d.path(), None).unwrap();
    let [a, b, c, e, f, g] = tabs(&s);
    // Three panes, and the divider that stayed moves before the undo.
    s.split_tabs(a.clone(), b.clone(), false).unwrap();
    s.split_tabs(b.clone(), c.clone(), true).unwrap();
    s.close_tab(b.clone()).unwrap();
    resize(&s, &a, 0, 70, false);
    let moved = s.layout(a.clone()).unwrap();
    let back = s.reopen(String::new()).unwrap();
    assert!(s.layout(back.id.clone()).is_none());
    let kept = s.layout(a.clone()).unwrap();
    assert_eq!(kept.revision, moved.revision);
    assert_eq!(kept.panes.len(), 2);
    assert_eq!(order(&s)[..3], [a.clone(), back.id, c.clone()]);
    // A pair whose sibling joined another split in the meantime, even when
    // that split has ended too.
    s.split_tabs(e.clone(), f.clone(), false).unwrap();
    s.close_tab(f.clone()).unwrap();
    s.split_tabs(e.clone(), g.clone(), true).unwrap();
    let l = s.layout(e.clone()).unwrap();
    s.remove_split(l.grid_id, l.revision).unwrap();
    let back = s.reopen(String::new()).unwrap();
    assert!(s.layout(back.id.clone()).is_none() && s.layout(e.clone()).is_none());
    // Any other close leaves the same doubt about a pair, so it is treated
    // the same way.
    s.split_tabs(e.clone(), back.id.clone(), false).unwrap();
    s.close_tab(back.id).unwrap();
    s.close_tab(g.clone()).unwrap();
    assert_ne!(s.reopen(String::new()).unwrap().id, g);
    let back = s.reopen(String::new()).unwrap();
    assert!(s.layout(back.id).is_none() && s.layout(e).is_none());
    assert!(s.reopen(String::new()).is_err());
    assert_eq!(s.layout(a).unwrap().revision, moved.revision);
    assert_eq!(s.sidebar().rows.len(), 6);
    assert_eq!(s.sidebar().conflicts, 0);
}

#[test]
fn history_and_a_tab_outside_the_split_reopen_as_plain_tabs() {
    let d = tempfile::tempdir().unwrap();
    let s = Session::desktop(d.path(), None).unwrap();
    let [a, b, c, other] = tabs(&s);
    s.split_tabs(a.clone(), b.clone(), false).unwrap();
    s.split_tabs(b.clone(), c.clone(), true).unwrap();
    let full = s.layout(a.clone()).unwrap();
    s.close_tab(other.clone()).unwrap();
    let back = s.reopen(String::new()).unwrap();
    assert!(s.layout(back.id).is_none());
    assert_eq!(s.layout(a.clone()).unwrap().revision, full.revision);
    s.close_tab(b).unwrap();
    let left = s.layout(a.clone()).unwrap();
    let saved = s.saved_tabs(String::new());
    assert_eq!(saved.len(), 1);
    let back = s
        .restore_tab(String::new(), saved[0].token.clone())
        .unwrap();
    assert!(s.layout(back.id.clone()).is_none());
    assert_eq!(s.layout(a).unwrap().revision, left.revision);
    assert_eq!(order(&s)[..3], [full.panes[0].tab.clone(), back.id, c]);
    assert!(s.reopen(String::new()).is_err());
    assert_eq!(s.sidebar().rows.len(), 4);
}

#[test]
fn a_close_on_another_device_can_be_undone_into_the_same_pane_here() {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, desk, phone) = paired(dir.path());
    let [a, b, c, p, q] = tabs(&desk);
    desk.split_tabs(a.clone(), b.clone(), false).unwrap();
    desk.split_tabs(b.clone(), c.clone(), true).unwrap();
    desk.split_tabs(p.clone(), q.clone(), true).unwrap();
    let panes = |s: &Session, tab: &String| s.layout(tab.clone()).map_or(0, |l| l.panes.len());
    wait_for("both splits", || {
        panes(&phone, &a) == 3 && panes(&phone, &p) == 2
    });
    let before = phone.layout(a.clone()).unwrap();
    desk.close_tab(b.clone()).unwrap();
    wait_for("the close", || panes(&phone, &a) == 2);
    let back = phone.reopen(String::new()).unwrap();
    let after = phone.layout(a.clone()).unwrap();
    assert_eq!(after.grid_id, before.grid_id);
    assert_eq!(shape(&after, &back.id, &b), shape(&before, "", ""));
    assert_eq!(ids(&after, &back.id), ids(&before, &b));
    wait_for("the restored pane", || {
        panes(&desk, &back.id) == 3 && phone.sidebar().pending == 0
    });
    // The closing device had the same undo. It must not add a second tab.
    assert!(desk.reopen(String::new()).is_err());
    // A pair ends on this device while it is locked.
    let pair = phone.layout(p.clone()).unwrap();
    phone.lock().unwrap();
    desk.close_tab(q.clone()).unwrap();
    wait_for("the second close to leave", || desk.sidebar().pending == 0);
    phone.unlock().unwrap();
    wait_for("the second close", || {
        phone.current_visit(q.clone()).is_none()
    });
    assert!(phone.layout(p.clone()).is_none());
    let back = phone.reopen(String::new()).unwrap();
    let after = phone.layout(p.clone()).unwrap();
    assert_ne!(after.grid_id, pair.grid_id);
    assert_eq!(shape(&after, &back.id, &q), shape(&pair, "", ""));
    assert_eq!(ids(&after, &back.id), ids(&pair, &q));
    wait_for("the rebuilt pair", || {
        panes(&desk, &back.id) == 2 && phone.sidebar().pending == 0
    });
    for s in [&desk, &phone] {
        assert_eq!(s.sidebar().rows.len(), 5);
        assert_eq!(s.sidebar().conflicts, 0);
        assert!(s.reopen(String::new()).is_err());
    }
    task.abort();
}

#[test]
fn two_devices_returning_one_tab_to_its_split_apply_the_same_layout_once() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, desk, phone) = paired(dir.path());
    let [a, b, c] = tabs(&desk);
    desk.split_tabs(a.clone(), b.clone(), false).unwrap();
    desk.split_tabs(b.clone(), c.clone(), true).unwrap();
    resize(&desk, &a, 0, 62, false);
    wait_for("the resized split", || {
        phone
            .layout(a.clone())
            .is_some_and(|l| l.panes.len() == 3 && l.dividers[0].first_percent == 62)
    });

    desk.close_tab(c).unwrap();
    wait_for("the closed pane", || {
        phone.saved_tabs(String::new()).len() == 1 && desk.sidebar().pending == 0
    });
    phone.set_online(false);
    wait_for("the phone to go offline", || !phone.sidebar().connected);
    let remote = phone.reopen(String::new()).unwrap();
    let local = desk.reopen(String::new()).unwrap();
    assert_eq!(remote.id, local.id);
    let first = desk.layout(local.id.clone()).unwrap();
    let second = phone.layout(remote.id.clone()).unwrap();
    assert_eq!(first.grid_id, second.grid_id);
    assert_ne!(first.revision, second.revision);
    wait_for("the desktop to publish its undo", || {
        desk.sidebar().pending == 0
    });
    phone.set_online(true);
    wait_for("both undos to settle", || {
        phone.sidebar().connected && phone.sidebar().pending == 0
    });

    for s in [&desk, &phone] {
        let restored = s.layout(local.id.clone()).unwrap();
        assert_eq!(restored.grid_id, first.grid_id);
        assert_eq!(restored.revision, first.revision);
        assert_eq!(restored.dividers[0].first_percent, 62);
        assert_eq!(restored.panes.len(), 3);
        assert_eq!(order(s).len(), 3);
        assert!(s.saved_tabs(String::new()).is_empty());
        assert_eq!(s.sidebar().conflicts, 0);
        assert!(s.edit_reviews(String::new()).is_empty());
    }
    task.abort();
}

/// Pane and divider IDs in layout order.
fn names(l: &Layout) -> Vec<String> {
    l.panes
        .iter()
        .chain(&l.dividers)
        .map(|r| r.id.clone())
        .collect()
}

/// One device closes a pane of a nested split of three. Both devices then
/// go offline and undo that close. `closer_first` picks the device whose
/// undo reaches the relay first.
fn both_devices_undo_one_close_offline(close: usize, closer_first: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (_service, task, desk, phone) = paired(dir.path());
    let all: [String; 3] = tabs(&desk);
    let [a, b, c] = all.clone();
    desk.split_tabs(a.clone(), b.clone(), false).unwrap();
    desk.split_tabs(b, c.clone(), true).unwrap();
    resize(&desk, &a, 0, 62, false);
    resize(&desk, &a, 1, 30, true);
    wait_for("the resized split", || {
        phone.layout(c.clone()).is_some_and(|l| {
            l.panes.len() == 3
                && l.dividers[0].first_percent == 62
                && l.dividers[1].first_percent == 30
        })
    });
    let before = phone.layout(c.clone()).unwrap();
    let listed = order(&phone);
    assert_eq!(listed, all);

    let gone = all[close].clone();
    desk.close_tab(gone.clone()).unwrap();
    wait_for("the shared close", || {
        phone.saved_tabs(String::new()).len() == 1
            && desk.sidebar().pending == 0
            && desk.sidebar().sequence == phone.sidebar().sequence
    });
    let shared = desk.sidebar().sequence;
    for s in [&desk, &phone] {
        s.set_online(false);
    }
    wait_for("both devices to go offline", || {
        !desk.sidebar().connected && !phone.sidebar().connected
    });

    // Neither device has seen the other's undo. They still pick the same
    // tab, panes and dividers, each under its own revision.
    let here = desk.reopen(String::new()).unwrap();
    let there = phone.reopen(String::new()).unwrap();
    assert_eq!(here.id, there.id);
    assert_ne!(here.id, gone);
    assert_ne!(here.navigation_id, there.navigation_id);
    let back = here.id.clone();
    let mine = desk.layout(back.clone()).unwrap();
    let theirs = phone.layout(back.clone()).unwrap();
    for l in [&mine, &theirs] {
        assert_eq!(l.grid_id, before.grid_id);
        assert_eq!(shape(l, &back, &gone), shape(&before, "", ""));
        assert_eq!(ids(l, &back), ids(&before, &gone));
    }
    assert_eq!(names(&mine), names(&theirs));
    assert_ne!(mine.revision, theirs.revision);

    let (early, late, won, lost, visit) = if closer_first {
        (&desk, &phone, &mine, &theirs, &here)
    } else {
        (&phone, &desk, &theirs, &mine, &there)
    };
    early.set_online(true);
    wait_for("the first undo to publish", || {
        early.sidebar().connected && early.sidebar().pending == 0
    });
    assert!(!late.sidebar().connected);
    assert_eq!(late.layout(back.clone()).unwrap().revision, lost.revision);
    late.set_online(true);
    wait_for("the second undo to settle", || {
        late.sidebar().connected
            && late.sidebar().pending == 0
            && early.sidebar().sequence == late.sidebar().sequence
    });

    let expected: Vec<String> = listed
        .iter()
        .map(|tab| {
            if *tab == gone {
                back.clone()
            } else {
                tab.clone()
            }
        })
        .collect();
    for s in [&desk, &phone] {
        // The first undo to arrive names the tab and the layout on both
        // devices. The second one is the same change, so it is not a conflict.
        let l = s.layout(back.clone()).unwrap();
        assert_eq!(l.grid_id, before.grid_id);
        assert_eq!(l.revision, won.revision);
        assert_eq!(shape(&l, &back, &gone), shape(&before, "", ""));
        assert_eq!(names(&l), names(won));
        assert_eq!(order(s), expected);
        let tab = s.current_visit(back.clone()).unwrap();
        assert_eq!(tab.navigation_id, visit.navigation_id);
        assert!(s.current_visit(gone.clone()).is_none());
        assert!(s.saved_tabs(String::new()).is_empty());
        assert!(s.reopen(String::new()).is_err());
        assert_eq!(s.sidebar().conflicts, 0);
        assert!(s.edit_reviews(String::new()).is_empty());
        // Each device sent one tab and one layout. Neither sent a
        // correction after it saw the other's copy.
        assert_eq!(s.sidebar().sequence, shared + 4);
    }
    task.abort();
}

#[test]
fn both_offline_undos_of_a_remote_close_agree_when_the_receiver_reconnects_first() {
    // The first pane of the nested pair. The closing device reconnects last.
    both_devices_undo_one_close_offline(1, false);
}

#[test]
fn both_offline_undos_of_a_remote_close_agree_when_the_closer_reconnects_first() {
    // The pane beside the nested pair. Undo gives its divider a new ID.
    both_devices_undo_one_close_offline(0, true);
}
