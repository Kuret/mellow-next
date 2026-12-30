use super::*;
use crate::{
    Action,
    peers::{paired, wait_for},
};

fn rename(session: &Session, item: &str, title: &str) {
    session
        .perform(Action::Rename, item.into(), title.into())
        .unwrap();
}

fn settle(session: &Session) {
    wait_for("the local outbox", || {
        let s = session.sidebar();
        s.connected && s.pending == 0
    });
}

fn race(first: &Session, second: &Session) -> (String, EditReview) {
    let tab = first
        .open_url(String::new(), "https://tides.test/".into())
        .unwrap();
    wait_for("a shared tab", || {
        second.current_visit(tab.id.clone()).is_some()
    });
    second.set_online(false);
    wait_for("the second device to disconnect", || {
        !second.sidebar().connected
    });
    rename(second, &tab.id, "From the shore");
    rename(first, &tab.id, "From the pier");
    settle(first);
    second.set_online(true);
    wait_for("both names", || {
        second.edit_reviews(String::new()).len() == 1
    });
    settle(second);
    let choice = second.edit_reviews(String::new()).remove(0);
    assert_eq!(choice.kind, "Tab name");
    assert_eq!(choice.mine, "From the shore");
    assert_eq!(choice.current, "From the pier");
    assert!(first.edit_reviews(String::new()).is_empty());
    (tab.id, choice)
}

#[test]
fn the_other_name_survives_restart_but_only_its_device_can_apply_it() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let (tab, choice) = race(&a, &b);
    assert!(matches!(
        a.resolve_edit(choice.clone(), true),
        Err(LabError::Changed)
    ));
    let mut altered = choice.clone();
    altered.mine = "Unreviewed".into();
    assert!(matches!(
        b.resolve_edit(altered, true),
        Err(LabError::Changed)
    ));
    b.lock().unwrap();
    assert!(b.edit_reviews(String::new()).is_empty());
    assert!(matches!(
        b.resolve_edit(choice.clone(), true),
        Err(LabError::Locked)
    ));
    drop(b);

    let phone = dir.path().join("phone");
    let b = Session::desktop(&phone, None).unwrap();
    assert_eq!(b.edit_reviews(String::new()), std::slice::from_ref(&choice));
    b.resolve_edit(choice.clone(), true).unwrap();
    wait_for("the new rename", || {
        a.sidebar().rows[0].title == choice.mine
    });
    settle(&b);
    assert_eq!(a.sidebar().rows[0].id, tab);
    assert!(matches!(
        b.resolve_edit(choice, true),
        Err(LabError::Changed)
    ));
    rename(&a, &tab, "Latest name");
    wait_for("the later rename", || {
        b.sidebar().rows[0].title == "Latest name"
    });
    assert!(b.edit_reviews(String::new()).is_empty());
    task.abort();
}

#[test]
fn an_offline_rename_chain_only_offers_the_final_choice() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let (tab, old) = race(&a, &b);
    b.set_online(false);
    wait_for("second disconnection", || !b.sidebar().connected);
    rename(&b, &tab, "Midway");
    rename(&b, &tab, "Final choice");
    rename(&a, &tab, "New destination");
    settle(&a);
    b.set_online(true);
    wait_for("competing changes", || b.sidebar().conflicts == 3);
    settle(&b);
    let list = b.edit_reviews(String::new());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].mine, "Final choice");
    assert_eq!(list[0].current, "New destination");
    assert!(matches!(b.resolve_edit(old, true), Err(LabError::Changed)));
    b.resolve_edit(list[0].clone(), false).unwrap();
    assert!(b.edit_reviews(String::new()).is_empty());
    assert_eq!(b.sidebar().pending, 0);
    task.abort();
}

#[test]
fn an_old_review_cannot_overwrite_a_newer_revision_or_reopen_a_closed_tab() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let (tab, choice) = race(&a, &b);
    rename(&a, &tab, "Different");
    rename(&a, &tab, &choice.current);
    wait_for("the same label at a new revision", || {
        b.edit_reviews(String::new())
            .first()
            .is_some_and(|e| e.current == choice.current && e.revision != choice.revision)
    });
    for use_mine in [true, false] {
        assert!(matches!(
            b.resolve_edit(choice.clone(), use_mine),
            Err(LabError::Changed)
        ));
    }
    let fresh = b.edit_reviews(String::new()).remove(0);
    a.close_tab(tab).unwrap();
    wait_for("the remote close", || b.sidebar().rows.is_empty());
    assert!(b.edit_reviews(String::new()).is_empty());
    assert!(matches!(
        b.resolve_edit(fresh, true),
        Err(LabError::Changed)
    ));
    assert_eq!(b.sidebar().pending, 0);
    task.abort();
}

#[test]
fn folder_and_space_decisions_are_local_scoped_and_durable() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let space = a.create_space("Charts".into()).unwrap();
    let folder = a
        .perform(Action::NewFolder, String::new(), "Reports".into())
        .unwrap();
    settle(&a);
    wait_for("a folder and a second Space", || {
        b.sidebar().sequence == a.sidebar().sequence
    });
    b.set_online(false);
    wait_for("offline", || !b.sidebar().connected);
    for (client, value) in [(&b, "Morning"), (&a, "Evening")] {
        rename(client, &folder, value);
        client
            .rename_space(space.clone(), format!("{value} charts"))
            .unwrap();
    }
    settle(&a);
    b.set_online(true);
    wait_for("two conflicts", || b.sidebar().conflicts == 2);
    settle(&b);
    let folder_choice = b.edit_reviews(String::new()).remove(0);
    assert_eq!(folder_choice.kind, "Folder name");
    assert_eq!(folder_choice.mine, "Morning");
    let list = b.edit_reviews(space.clone());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, "Space name");
    let at = b.sidebar().sequence;
    b.resolve_edit(folder_choice.clone(), false).unwrap();
    assert_eq!(b.sidebar().pending, 0);
    assert_eq!(b.sidebar().sequence, at);
    assert_eq!(b.sidebar().rows[0].title, "Evening");
    assert!(matches!(
        b.resolve_edit(folder_choice, true),
        Err(LabError::Changed)
    ));
    drop(b);
    let b = Session::desktop(&dir.path().join("phone"), None).unwrap();
    assert!(b.edit_reviews(String::new()).is_empty());
    b.resolve_edit(list[0].clone(), true).unwrap();
    wait_for("the chosen Space name", || {
        a.workspace(space.clone()).space_name == "Morning charts"
    });
    task.abort();
}

#[test]
fn names_in_a_locked_space_never_enter_ordinary_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let phrase = "several very quiet miles".to_string();
    let x = a
        .create_protected(a.begin_protected().unwrap(), phrase.clone())
        .unwrap();
    wait_for("a protected Space", || !b.protected_spaces().is_empty());
    let id = b.protected_spaces()[0].id.clone();
    let open = || {
        b.open_protected(b.begin_protected().unwrap(), id.clone(), phrase.clone())
            .unwrap()
    };
    let y = open();
    let (_, choice) = race(&x, &y);
    assert!(b.edit_reviews(String::new()).is_empty());
    assert!(b.resolve_edit(choice.clone(), true).is_err());
    y.lock().unwrap();
    assert!(y.edit_reviews(String::new()).is_empty());
    assert!(matches!(
        y.resolve_edit(choice.clone(), true),
        Err(LabError::Locked)
    ));
    drop(y);
    let unlocked = open();
    assert_eq!(
        unlocked.edit_reviews(String::new()),
        std::slice::from_ref(&choice)
    );
    unlocked.resolve_edit(choice, false).unwrap();
    assert!(unlocked.edit_reviews(String::new()).is_empty());
    task.abort();
}
fn folder(s: &Session, title: &str) -> String {
    s.perform(Action::NewFolder, String::new(), title.into())
        .unwrap()
}

fn tab(s: &Session, name: &str) -> String {
    let v = s
        .open_url(String::new(), format!("https://test.example/{name}"))
        .unwrap();
    rename(s, &v.id, name);
    v.id
}

fn separate(a: &Session, b: &Session) {
    settle(a);
    wait_for("the common base", || {
        b.sidebar().connected && a.sidebar().sequence == b.sidebar().sequence
    });
    b.set_online(false);
    wait_for("offline", || !b.sidebar().connected);
}

fn rejoin(a: &Session, b: &Session) -> EditReview {
    settle(a);
    b.set_online(true);
    wait_for("the failed edit", || b.sidebar().conflicts == 1);
    settle(b);
    let list = b.edit_reviews(String::new());
    assert_eq!(list.len(), 1);
    assert!(a.edit_reviews(String::new()).is_empty());
    list.into_iter().next().unwrap()
}

#[test]
fn the_review_targets_the_exact_placement_and_survives_another_rename() {
    use crate::DropTarget::*;
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let other = a.create_space("Other".into()).unwrap();
    let source = folder(&a, "Bay");
    let target = folder(&a, "Pier");
    let anchor = tab(&a, "Ferry");
    let moving = tab(&a, "Tickets");
    a.relocate(anchor.clone(), Inside, target.clone()).unwrap();
    separate(&a, &b);
    b.relocate(moving.clone(), Before, anchor.clone()).unwrap();
    a.relocate(moving.clone(), Inside, source.clone()).unwrap();
    let offer = rejoin(&a, &b);
    assert!(b.edit_reviews(other).is_empty());
    assert!(offer.current.contains("Bay"));
    assert!(offer.mine.contains("Pier"));
    assert!(offer.mine.contains("before Ferry"));
    assert_eq!(offer.kind, "Tab position");
    assert_eq!(offer.blocked, None);
    rename(&a, &anchor, "North");
    wait_for("the updated anchor", || {
        b.edit_reviews(String::new())[0]
            .mine
            .contains("before North")
    });
    assert!(matches!(
        b.resolve_edit(offer, true),
        Err(LabError::Changed)
    ));
    b.resolve_edit(b.edit_reviews(String::new()).remove(0), true)
        .unwrap();
    wait_for("the new position", || {
        a.sidebar()
            .rows
            .windows(2)
            .any(|p| p[0].id == moving && p[0].parent_id == target && p[1].id == anchor)
    });
    assert!(b.edit_reviews(String::new()).is_empty());
    task.abort();
}

#[test]
fn a_rejected_cycle_is_visible_but_the_move_cannot_be_forced() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let bay = folder(&a, "Bay");
    let pier = folder(&a, "Pier");
    separate(&a, &b);
    b.relocate(bay.clone(), crate::DropTarget::Inside, pier.clone())
        .unwrap();
    a.relocate(pier.clone(), crate::DropTarget::Inside, bay.clone())
        .unwrap();
    let offer = rejoin(&a, &b);
    assert_eq!(offer.kind, "Folder position");
    assert!(offer.mine.contains("Pier"));
    assert!(offer.blocked.as_deref().unwrap().contains("inside itself"));
    let mut forged = offer.clone();
    forged.blocked = None;
    for choice in [offer.clone(), forged] {
        assert!(matches!(
            b.resolve_edit(choice, true),
            Err(LabError::Changed)
        ));
    }
    b.resolve_edit(offer, false).unwrap();
    assert!(b.edit_reviews(String::new()).is_empty());
    assert_eq!(b.sidebar().pending, 0);
    assert!(
        b.sidebar()
            .rows
            .iter()
            .any(|r| r.id == pier && r.parent_id == bay)
    );
    task.abort();
}

#[test]
fn crossed_folder_moves_keep_their_tabs_and_splits_through_restarts() {
    use crate::DropTarget::Inside;
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let phone = dir.path().join("phone");
    let bay = folder(&a, "Bay");
    let pier = folder(&a, "Pier");
    let fill = |parent: &String, names: [&str; 3]| {
        let tabs = names.map(|name| tab(&a, name));
        for id in &tabs {
            a.relocate(id.clone(), Inside, parent.clone()).unwrap();
        }
        a.split_tabs(tabs[0].clone(), tabs[1].clone(), false)
            .unwrap();
        let grid = a.layout(tabs[0].clone()).unwrap().grid_id;
        (tabs, grid)
    };
    let in_bay = fill(&bay, ["Map", "Notes", "Tickets"]);
    let in_pier = fill(&pier, ["Tides", "Ferry", "Ledger"]);
    separate(&a, &b);
    let sequence = b.sidebar().sequence;
    a.set_online(false);
    wait_for("both devices offline", || !a.sidebar().connected);
    a.relocate(pier.clone(), Inside, bay.clone()).unwrap();
    b.relocate(bay.clone(), Inside, pier.clone()).unwrap();
    assert_eq!(b.sidebar().pending, 1);
    drop(b);
    a.set_online(true);
    settle(&a);

    // Every row once, in order, with its parent, depth and split position.
    let mut expected = vec![(bay.clone(), String::new(), 0u32, String::new(), 0u32)];
    let mut contents = |parent: &String, depth, (tabs, grid): ([String; 3], String)| {
        for (id, grid, pane) in [(0, &grid, 0), (1, &grid, 1), (2, &String::new(), 0)] {
            expected.push((tabs[id].clone(), parent.clone(), depth, grid.clone(), pane));
        }
        if depth == 1 {
            expected.push((pier.clone(), bay.clone(), 1, String::new(), 0));
        }
    };
    contents(&bay, 1, in_bay);
    contents(&pier, 2, in_pier);
    let check = |s: &Session| {
        let rows = s.sidebar().rows.into_iter();
        let tree: Vec<_> = rows
            .map(|r| (r.id, r.parent_id, r.depth, r.grid_id, r.pane_index))
            .collect();
        assert_eq!(tree, expected);
        assert_eq!(s.sidebar().pending, 0);
        assert_eq!(s.sidebar().sequence, sequence + 2);
    };

    // The unsent move survives a restart and becomes a review on reconnect.
    let b = Session::desktop(&phone, None).unwrap();
    wait_for("the rejected move", || b.sidebar().conflicts == 1);
    settle(&b);
    wait_for("the full log", || a.sidebar().sequence == sequence + 2);
    let list = b.edit_reviews(String::new());
    assert_eq!(list.len(), 1);
    let offer = list[0].clone();
    assert_eq!(offer.kind, "Folder position");
    assert!(offer.current.starts_with("Bay · "));
    assert!(offer.mine.starts_with("Bay · "));
    assert!(offer.mine.ends_with(" › Bay › Pier"));
    assert!(offer.blocked.as_deref().unwrap().contains("inside itself"));
    assert!(a.edit_reviews(String::new()).is_empty());
    check(&a);
    check(&b);
    drop(b);

    let b = Session::desktop(&phone, None).unwrap();
    settle(&b);
    assert_eq!(b.edit_reviews(String::new()), std::slice::from_ref(&offer));
    assert!(matches!(
        b.resolve_edit(offer.clone(), true),
        Err(LabError::Changed)
    ));
    check(&b);
    assert_eq!(b.edit_reviews(String::new()), std::slice::from_ref(&offer));
    b.resolve_edit(offer, false).unwrap();
    drop(b);

    let b = Session::desktop(&phone, None).unwrap();
    settle(&b);
    assert!(b.edit_reviews(String::new()).is_empty());
    check(&a);
    check(&b);
    task.abort();
}

#[test]
fn a_new_split_blocks_replay_of_a_move_to_essentials() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let pier = folder(&a, "Pier");
    let x = tab(&a, "X");
    let y = tab(&a, "Y");
    separate(&a, &b);
    b.relocate(x.clone(), crate::DropTarget::Essentials, String::new())
        .unwrap();
    a.relocate(x.clone(), crate::DropTarget::Inside, pier)
        .unwrap();
    let offer = rejoin(&a, &b);
    assert!(offer.blocked.is_none());
    a.split_tabs(x.clone(), y, false).unwrap();
    wait_for("the new split", || b.layout(x.clone()).is_some());
    assert!(matches!(
        b.resolve_edit(offer, true),
        Err(LabError::Changed)
    ));
    let blocked = b.edit_reviews(String::new()).remove(0);
    assert!(blocked.blocked.as_deref().unwrap().contains("split"));
    assert!(matches!(
        b.resolve_edit(blocked, true),
        Err(LabError::Changed)
    ));
    assert_eq!(b.layout(x).unwrap().panes.len(), 2);
    assert_eq!(b.sidebar().pending, 0);
    task.abort();
}
fn resize(s: &Session, tab: &str, percent: u8, stacked: bool) {
    let l = s.layout(tab.into()).unwrap();
    s.set_divider(
        l.grid_id,
        l.revision,
        l.dividers[0].id.clone(),
        percent,
        stacked,
    )
    .unwrap();
}

#[test]
fn the_selected_layout_keeps_nested_panes_and_rejects_an_old_review() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let first = tab(&a, "First");
    let other = tab(&a, "Second");
    let last = tab(&a, "Third");
    a.split_tabs(first.clone(), other.clone(), false).unwrap();
    a.split_tabs(other.clone(), last, true).unwrap();
    let initial = a.layout(first.clone()).unwrap();
    separate(&a, &b);
    resize(&b, &first, 63, true);
    resize(&a, &first, 35, false);
    let stale = rejoin(&a, &b);
    assert_eq!(stale.kind, "Split layout");
    assert_eq!(stale.blocked, None);
    assert!(stale.current.contains("Left 35% · First"));
    assert!(stale.mine.contains("Top 63% · First"));
    assert!(stale.mine.contains("  Bottom 50% · Third"));
    resize(&a, &first, 55, false);
    wait_for("the second layout", || {
        b.layout(first.clone()).unwrap().dividers[0].first_percent == 55
    });
    assert!(matches!(
        b.resolve_edit(stale, true),
        Err(LabError::Changed)
    ));
    b.resolve_edit(b.edit_reviews(String::new()).remove(0), true)
        .unwrap();
    wait_for("restored position", || {
        a.layout(first.clone()).unwrap().dividers[0].first_percent == 63
    });
    for peer in [&a, &b] {
        let layout = peer.layout(first.clone()).unwrap();
        assert_eq!(layout.grid_id, initial.grid_id);
        assert!(layout.dividers[0].vertical);
        assert_eq!(layout.panes.len(), 3);
        for (now, before) in layout.panes.iter().zip(&initial.panes) {
            assert_eq!(now.tab, before.tab);
            assert_eq!(now.id, before.id);
        }
        assert!(peer.edit_reviews(String::new()).is_empty());
    }
    task.abort();
}

#[test]
fn apply_a_split_to_the_same_two_tabs_without_creating_a_second_grid() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let x = tab(&a, "Forecast");
    let y = tab(&a, "Forecast");
    separate(&a, &b);
    b.split_tabs(x.clone(), y.clone(), true).unwrap();
    a.split_tabs(x.clone(), y.clone(), false).unwrap();
    let choice = rejoin(&a, &b);
    let first = a.layout(x.clone()).unwrap();
    assert!(choice.mine.contains("Forecast (1)"));
    assert!(choice.mine.contains("Forecast (2)"));
    b.resolve_edit(choice, true).unwrap();
    wait_for("accepted layout", || {
        a.layout(x.clone()).unwrap().dividers[0].vertical
    });
    let active = a.layout(y).unwrap();
    assert_eq!(active.grid_id, first.grid_id);
    assert_eq!(active.dividers[0].id, first.dividers[0].id);
    assert_eq!(active.panes[0].id, first.panes[0].id);
    assert_eq!(active.panes[1].id, first.panes[1].id);
    assert!(b.edit_reviews(String::new()).is_empty());
    task.abort();
}

#[test]
fn a_dissolved_split_gets_a_new_id_only_after_an_explicit_restore() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let x = tab(&a, "Map");
    let y = tab(&a, "Table");
    a.split_tabs(x.clone(), y.clone(), false).unwrap();
    let original = a.layout(x.clone()).unwrap().grid_id;
    separate(&a, &b);
    resize(&b, &x, 30, true);
    a.perform(Action::Split, x.clone(), String::new()).unwrap();
    let choice = rejoin(&a, &b);
    assert_eq!(choice.current, "Separate tabs");
    assert!(a.layout(y.clone()).is_none());
    assert!(b.layout(x.clone()).is_none());
    b.resolve_edit(choice, true).unwrap();
    wait_for("new split", || a.layout(y.clone()).is_some());
    let new = a.layout(y).unwrap();
    assert_ne!(new.grid_id, original);
    assert_eq!(new.grid_id, b.layout(x).unwrap().grid_id);
    assert_eq!(new.dividers[0].first_percent, 30);
    task.abort();
}

#[test]
fn a_split_choice_never_displaces_another_tab_or_reveals_a_closed_one() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let x = tab(&a, "Map");
    let y = tab(&a, "Weather");
    let z = tab(&a, "Table");
    separate(&a, &b);
    b.split_tabs(x.clone(), y.clone(), false).unwrap();
    a.split_tabs(x.clone(), z.clone(), true).unwrap();
    let choice = rejoin(&a, &b);
    assert!(choice.blocked.as_deref().unwrap().contains("other tabs"));
    assert!(matches!(
        b.resolve_edit(choice, true),
        Err(LabError::Changed)
    ));
    a.close_tab(y.clone()).unwrap();
    wait_for("removal", || b.current_visit(y.clone()).is_none());
    let blocked = b.edit_reviews(String::new()).remove(0);
    assert!(!blocked.mine.contains("Weather"));
    assert!(blocked.blocked.is_some());
    b.resolve_edit(blocked, false).unwrap();
    assert!(b.edit_reviews(String::new()).is_empty());
    assert_eq!(b.layout(x).unwrap().grid_id, a.layout(z).unwrap().grid_id);
    assert_eq!(b.sidebar().pending, 0);
    task.abort();
}
#[test]
fn separate_dividers_converge_without_overwriting_either_adjustment() {
    let dir = tempfile::tempdir().unwrap();
    let (_runtime, task, a, b) = paired(dir.path());
    let first = tab(&a, "Bay");
    let other = tab(&a, "Pier");
    let last = tab(&a, "Ridge");
    a.split_tabs(first.clone(), other.clone(), false).unwrap();
    a.split_tabs(other.clone(), last, true).unwrap();
    separate(&a, &b);
    let initial = b.layout(first.clone()).unwrap();
    let base_sequence = b.sidebar().sequence;
    b.set_divider(
        initial.grid_id.clone(),
        initial.revision.clone(),
        initial.dividers[1].id.clone(),
        42,
        true,
    )
    .unwrap();
    resize(&a, &first, 65, false);
    resize(&a, &first, 59, false);
    settle(&a);
    b.set_online(true);
    wait_for("the compatible resizes", || {
        [&a, &b].into_iter().all(|s| {
            let layout = s.layout(first.clone()).unwrap();
            layout.dividers[0].first_percent == 59 && layout.dividers[1].first_percent == 42
        })
    });
    settle(&b);
    for s in [&a, &b] {
        assert_eq!(s.sidebar().sequence, base_sequence + 4);
        assert!(s.edit_reviews(String::new()).is_empty());
        assert_eq!(s.layout(first.clone()).unwrap().grid_id, initial.grid_id);
    }
    drop(b);
    let b = Session::desktop(&dir.path().join("phone"), None).unwrap();
    assert!(b.edit_reviews(String::new()).is_empty());
    assert_eq!(b.layout(first).unwrap().dividers[1].first_percent, 42);
    task.abort();
}

#[test]
fn detaching_a_pane_keeps_an_independent_resize_in_either_sync_order() {
    for offline_detach in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, a, b) = paired(dir.path());
        let [bay, pier, ridge] = ["Bay", "Pier", "Ridge"].map(|name| tab(&a, name));
        a.split_tabs(bay.clone(), pier.clone(), false).unwrap();
        a.split_tabs(pier.clone(), ridge.clone(), true).unwrap();
        separate(&a, &b);
        let before = b.layout(ridge.clone()).unwrap();
        let sequence = b.sidebar().sequence;
        let (detach, adjust) = if offline_detach { (&b, &a) } else { (&a, &b) };
        detach
            .detach_pane(before.grid_id.clone(), before.revision, ridge.clone())
            .unwrap();
        resize(adjust, &bay, 65, false);
        settle(&a);
        b.set_online(true);
        wait_for("the two edits and any retry", || {
            let at = b.sidebar();
            at.connected
                && at.pending == 0
                && at.sequence >= sequence + 2
                && a.sidebar().sequence == at.sequence
        });
        for client in [&a, &b] {
            let now = client.layout(pier.clone()).unwrap();
            assert!(
                client.layout(ridge.clone()).is_none(),
                "offline detach {offline_detach}"
            );
            assert!(client.current_visit(ridge.clone()).is_some());
            assert_eq!(now.grid_id, before.grid_id);
            assert_eq!(now.panes.len(), 2);
            assert_eq!(now.dividers[0].id, before.dividers[0].id);
            assert_eq!(now.dividers[0].first_percent, 65);
            assert_eq!(client.sidebar().sequence, sequence + 3);
            assert!(client.edit_reviews(String::new()).is_empty());
        }
        drop(b);
        let b = Session::desktop(&dir.path().join("phone"), None).unwrap();
        assert!(b.layout(ridge).is_none());
        assert_eq!(b.layout(pier).unwrap().dividers[0].first_percent, 65);
        assert!(b.edit_reviews(String::new()).is_empty());
        task.abort();
    }
}

#[test]
fn moving_a_pane_to_a_space_never_hides_an_offline_swap_of_the_others() {
    for swap_arrives_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, a, b) = paired(dir.path());
        let work = a.create_space("Work".into()).unwrap();
        let [map, notes, table] = ["Map", "Notes", "Table"].map(|name| tab(&a, name));
        a.split_tabs(map.clone(), notes.clone(), false).unwrap();
        a.split_tabs(notes.clone(), table.clone(), true).unwrap();
        let l = a.layout(map.clone()).unwrap();
        a.set_divider(l.grid_id, l.revision, l.dividers[1].id.clone(), 30, true)
            .unwrap();
        separate(&a, &b);
        let before = b.layout(map.clone()).unwrap();
        let sequence = b.sidebar().sequence;

        // Drag the lower pane onto the top edge of the one above it.
        let swap = |s: &Session| {
            let rows = s.sidebar().rows;
            let pick = |id: &String| rows.iter().find(|r| r.id == *id).unwrap().into();
            let revision = s.layout(notes.clone()).unwrap().revision;
            s.split_at(
                String::new(),
                vec![pick(&table)],
                pick(&notes),
                Some(revision),
                crate::SplitEdge::Top,
            )
            .unwrap();
        };
        let leave = |s: &Session| {
            s.relocate(map.clone(), crate::DropTarget::Space, work.clone())
                .unwrap();
        };
        if swap_arrives_first {
            leave(&b);
            swap(&a);
            settle(&a);
            b.set_online(true);
        } else {
            swap(&b);
            leave(&a);
            // The swap still names a tab that left. Show it for review, but
            // never pull that tab back or resend the old layout.
            let offer = rejoin(&a, &b);
            assert_eq!(offer.kind, "Split layout");
            let reason = offer.blocked.as_deref().unwrap();
            assert!(reason.contains("moved out of this Space"));
            assert!(b.edit_reviews(work.clone()).is_empty());
            assert!(matches!(
                b.resolve_edit(offer.clone(), true),
                Err(LabError::Changed)
            ));
            let kept = b.layout(notes.clone()).unwrap();
            assert_eq!(kept.panes[0].tab, notes);
            b.resolve_edit(offer, false).unwrap();
            // The remaining pair accepts the same drag again.
            swap(&b);
        }
        wait_for("the move and the swap on both devices", || {
            let at = b.sidebar();
            at.connected
                && at.pending == 0
                && a.sidebar().sequence == at.sequence
                && [&a, &b].into_iter().all(|s| {
                    s.layout(notes.clone())
                        .is_some_and(|l| l.panes.len() == 2 && l.panes[0].tab == table)
                })
        });
        for s in [&a, &b] {
            let ids = |space: &str| -> Vec<_> {
                let rows = s.workspace(space.into()).rows;
                rows.into_iter().map(|r| r.id).collect()
            };
            assert_eq!(ids(&work), std::slice::from_ref(&map));
            assert_eq!(ids(""), [notes.clone(), table.clone()]);
            assert!(s.layout(map.clone()).is_none());
            let now = s.layout(notes.clone()).unwrap();
            assert_eq!(now.grid_id, before.grid_id);
            assert_eq!(now.dividers[0].id, before.dividers[1].id);
            assert_eq!(now.dividers[0].first_percent, 30);
            assert!(now.dividers[0].vertical);
            assert_eq!(now.panes[0].id, before.panes[2].id);
            assert_eq!(now.panes[1].id, before.panes[1].id);
            assert!(s.edit_reviews(String::new()).is_empty());
            assert!(s.edit_reviews(work.clone()).is_empty());
            // One move and one swap. The rejected swap also has a place in
            // the log, but nothing was resent without the user.
            let edits = if swap_arrives_first { 2 } else { 3 };
            assert_eq!(s.sidebar().sequence, sequence + edits);
        }
        if swap_arrives_first {
            assert_eq!(b.sidebar().conflicts, 0);
        }
        task.abort();
    }
}

#[test]
fn moving_an_essential_to_a_space_conflicts_with_an_offline_essential_reorder() {
    use crate::DropTarget::{Before, Essentials, Space};
    for move_to_space_wins in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, a, b) = paired(dir.path());
        let work = a.create_space("Work".into()).unwrap();
        let first = tab(&a, "Alpha");
        let shared = tab(&a, "Shared");
        for id in [&first, &shared] {
            a.relocate(id.clone(), Essentials, String::new()).unwrap();
        }
        separate(&a, &b);
        if move_to_space_wins {
            b.relocate(shared.clone(), Before, first.clone()).unwrap();
            a.relocate(shared.clone(), Space, work.clone()).unwrap();
        } else {
            b.relocate(shared.clone(), Space, work.clone()).unwrap();
            a.relocate(shared.clone(), Before, first.clone()).unwrap();
        }
        settle(&a);
        b.set_online(true);
        wait_for("the competing essential move", || {
            b.sidebar().conflicts == 1
        });
        settle(&b);
        assert!(a.edit_reviews(String::new()).is_empty());
        assert!(a.edit_reviews(work.clone()).is_empty());
        let home_reviews = b.edit_reviews(String::new());
        let work_reviews = b.edit_reviews(work.clone());
        assert_eq!(work_reviews.len(), 1);
        let offer = work_reviews[0].clone();
        assert_eq!(offer.kind, "Tab position");
        assert_eq!(offer.blocked, None);
        if move_to_space_wins {
            assert!(home_reviews.is_empty());
            assert!(offer.current.contains("Work"));
            assert!(offer.mine.contains("Essentials"));
            assert!(offer.mine.contains("before Alpha"));
        } else {
            assert_eq!(home_reviews.len(), 1);
            assert!(offer.current.contains("Essentials"));
            assert!(offer.mine.contains("Work"));
        }
        b.resolve_edit(offer, true).unwrap();
        wait_for("the resolved essential placement", || {
            if move_to_space_wins {
                let ids: Vec<_> = a.sidebar().essentials.into_iter().map(|r| r.id).collect();
                ids == [shared.clone(), first.clone()] && a.workspace(work.clone()).rows.is_empty()
            } else {
                a.sidebar().essentials.len() == 1
                    && a.workspace(work.clone())
                        .rows
                        .iter()
                        .any(|r| r.id == shared)
            }
        });
        assert!(b.edit_reviews(String::new()).is_empty());
        assert!(b.edit_reviews(work).is_empty());
        task.abort();
    }
}

#[test]
fn closing_a_shared_essential_wins_over_an_offline_move_to_a_space() {
    use crate::DropTarget::{Essentials, Space};
    for move_wins_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, a, b) = paired(dir.path());
        let work = a.create_space("Work".into()).unwrap();
        let shared = tab(&a, "Shared");
        a.relocate(shared.clone(), Essentials, String::new())
            .unwrap();
        separate(&a, &b);
        if move_wins_first {
            b.close_tab(shared.clone()).unwrap();
            a.relocate(shared.clone(), Space, work.clone()).unwrap();
        } else {
            b.relocate(shared.clone(), Space, work.clone()).unwrap();
            a.close_tab(shared.clone()).unwrap();
        }
        settle(&a);
        b.set_online(true);
        wait_for("the close to win on both devices", || {
            let at = b.sidebar();
            at.connected
                && at.pending == 0
                && a.current_visit(shared.clone()).is_none()
                && b.current_visit(shared.clone()).is_none()
                && a.sidebar().sequence == at.sequence
        });
        for peer in [&a, &b] {
            assert!(peer.sidebar().essentials.is_empty());
            assert!(peer.workspace(work.clone()).rows.is_empty());
            assert!(peer.edit_reviews(String::new()).is_empty());
            assert!(peer.edit_reviews(work.clone()).is_empty());
        }
        let (mover, closer) = if move_wins_first { (&a, &b) } else { (&b, &a) };
        assert!(mover.saved_tabs(String::new()).is_empty());
        assert_eq!(mover.saved_tabs(work.clone()).len(), 1);
        assert!(mover.reopen(String::new()).is_err());
        assert_eq!(closer.saved_tabs(String::new()).len(), 1);
        assert_eq!(closer.saved_tabs(work.clone()).len(), 1);
        let restored = if move_wins_first {
            a.reopen(work.clone()).unwrap()
        } else {
            a.reopen(String::new()).unwrap()
        };
        assert_ne!(restored.id, shared);
        wait_for("the reopened tab on the peer", || {
            b.current_visit(restored.id.clone()).is_some()
        });
        for peer in [&a, &b] {
            if move_wins_first {
                assert!(peer.sidebar().essentials.is_empty());
                assert_eq!(peer.workspace(work.clone()).rows.len(), 1);
                assert_eq!(peer.workspace(work.clone()).rows[0].id, restored.id);
            } else {
                assert_eq!(peer.sidebar().essentials.len(), 1);
                assert_eq!(peer.sidebar().essentials[0].id, restored.id);
                assert!(peer.workspace(work.clone()).rows.is_empty());
            }
            assert!(peer.saved_tabs(String::new()).is_empty());
            assert!(peer.saved_tabs(work.clone()).is_empty());
            assert!(peer.reopen(String::new()).is_err());
            assert!(peer.reopen(work.clone()).is_err());
        }
        task.abort();
    }
}
