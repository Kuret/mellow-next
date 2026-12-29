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
