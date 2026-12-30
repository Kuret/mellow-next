use super::*;
use crate::{Action, DropTarget};
use mellow_model::{Command, Placement};

fn full(session: &Session) -> Sidebar {
    let patch = session.workspace_patch(String::new(), String::new());
    assert!(patch.runs.is_empty());
    patch.fresh
}

fn check(session: &Session, view: &mut Sidebar) -> usize {
    let response = session.workspace_patch(view.space_id.clone(), view.cursor.clone());
    let fresh = response.fresh.rows.len();
    *view = response.materialize(std::mem::take(&mut view.rows));
    let mut expected = session.workspace(view.space_id.clone());
    expected.cursor = view.cursor.clone();
    assert_eq!(*view, expected);
    fresh
}

fn library(session: &Session, count: u128) {
    session
        .client
        .edit_batch(|_, push| {
            for n in 1..=count {
                push(Command::Open {
                    id: Id::from_u128(n),
                    at: Placement::end(HOME),
                    title: format!("Paper {n}"),
                    url: format!("https://example.test/notes/{n}"),
                });
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn connected_does_not_mean_all_local_edits_have_arrived() {
    use crate::sidebar::sidebar;
    use mellow_sync::Connection;

    let dir = tempfile::tempdir().unwrap();
    let session = Session::desktop(dir.path(), None).unwrap();
    library(&session, 2);
    let mut snap = (*session.client.snapshot()).clone();
    assert!(snap.pending > 0);
    assert_eq!(sidebar(&snap, false, HOME).status, "Local only");
    snap.connection = Connection::Offline;
    assert_eq!(sidebar(&snap, true, HOME).status, "Offline");
    snap.connection = Connection::Connected;
    let uploading = sidebar(&snap, true, HOME);
    assert!(uploading.connected);
    assert_eq!(uploading.status, "Syncing");
    snap.pending = 0;
    assert_eq!(sidebar(&snap, true, HOME).status, "Live");
}

#[test]
fn unchanged_runs_keep_their_order_across_insertions_moves_and_closes() {
    let root = tempfile::tempdir().unwrap();
    let session = Session::desktop(root.path(), None).unwrap();
    library(&session, 256);
    let mut side = full(&session);
    assert_eq!(side.rows.len(), 256);
    let old = side.cursor.clone();
    assert_eq!(check(&session, &mut side), 0);
    let id = |n| Id::from_u128(n).to_string();
    session
        .perform(Action::Rename, id(100), "Rocks".into())
        .unwrap();
    assert_eq!(check(&session, &mut side), 1);
    session.relocate(id(3), DropTarget::Before, id(1)).unwrap();
    assert_eq!(check(&session, &mut side), 1);
    session
        .relocate(id(250), DropTarget::Essentials, String::new())
        .unwrap();
    assert_eq!(check(&session, &mut side), 0);
    assert_eq!(side.essentials[0].id, id(250));
    session
        .perform(Action::Close, id(2), String::new())
        .unwrap();
    assert_eq!(check(&session, &mut side), 0);
    session
        .open_url(side.space_id.clone(), "https://example.test/end".into())
        .unwrap();
    assert_eq!(check(&session, &mut side), 1);
    let stale = session.workspace_patch(side.space_id.clone(), old);
    assert!(stale.runs.is_empty());
    assert_eq!(stale.fresh.rows, side.rows);
    // A competing reader cannot invalidate another shell's displayed data.
    assert_eq!(check(&session, &mut side), 255);
}

#[test]
fn ancestor_and_layout_changes_can_invalidate_an_unchanged_tab() {
    let root = tempfile::tempdir().unwrap();
    let s = Session::desktop(root.path(), None).unwrap();
    library(&s, 4);
    let id = |n| Id::from_u128(n).to_string();
    let folder = s
        .perform(Action::NewFolder, String::new(), "Work".into())
        .unwrap();
    let parent = s
        .perform(Action::NewFolder, String::new(), "Archive".into())
        .unwrap();
    s.relocate(id(1), DropTarget::Inside, folder.clone())
        .unwrap();
    let mut side = full(&s);
    s.relocate(folder.clone(), DropTarget::Inside, parent.clone())
        .unwrap();
    assert_eq!(check(&s, &mut side), 3);
    assert_eq!(side.rows.last().unwrap().depth, 2);
    s.perform(Action::Close, parent, String::new()).unwrap();
    check(&s, &mut side);
    assert!(side.rows.last().unwrap().recovered);
    s.perform(Action::GlobalEngine, String::new(), String::new())
        .unwrap();
    assert_eq!(check(&s, &mut side), 4);
    s.perform(Action::TabEngine, id(3), String::new()).unwrap();
    check(&s, &mut side);
    s.perform(Action::SpaceEngine, side.space_id.clone(), String::new())
        .unwrap();
    check(&s, &mut side);
    s.perform(Action::SpaceEngine, side.space_id.clone(), String::new())
        .unwrap();
    assert_eq!(check(&s, &mut side), 3);
    s.split_tabs(id(2), id(3), false).unwrap();
    assert_eq!(check(&s, &mut side), 2);
    s.perform(Action::Swap, id(2), String::new()).unwrap();
    assert_eq!(check(&s, &mut side), 2);
    s.perform(Action::Close, id(3), String::new()).unwrap();
    assert_eq!(check(&s, &mut side), 1);
    assert!(side.rows.iter().all(|r| !r.split));
}

#[test]
fn a_page_title_without_a_revision_change_rebuilds_only_its_row() {
    let root = tempfile::tempdir().unwrap();
    let s = Session::desktop(root.path(), None).unwrap();
    library(&s, 10);
    let mut side = full(&s);
    let row = &side.rows[5];
    s.client
        .edit(Command::DocumentTitle {
            id: row.id.parse().unwrap(),
            navigation: row.navigation_id.parse().unwrap(),
            title: "Climate observations".into(),
        })
        .unwrap();
    assert_eq!(check(&s, &mut side), 1);
    assert_eq!(side.rows[5].title, "Climate observations");
    let other = s.create_space("Other".into()).unwrap();
    let changed = s.workspace_patch(other, side.cursor.clone());
    assert!(changed.runs.is_empty() && changed.fresh.rows.is_empty());
    s.lock().unwrap();
    let hidden = s.workspace_patch(String::new(), side.cursor);
    assert!(hidden.runs.is_empty());
    assert!(hidden.fresh.locked && hidden.fresh.cursor.is_empty());
    assert!(s.sidebar_index.lock().unwrap().rows.is_empty());
}

#[test]
fn the_index_alone_cannot_keep_a_closed_node_alive() {
    let root = tempfile::tempdir().unwrap();
    let s = Session::desktop(root.path(), None).unwrap();
    library(&s, 1);
    let mut view = full(&s);
    let node = s.sidebar_index.lock().unwrap().rows[&Id::from_u128(1)]
        .node
        .clone();
    s.lock().unwrap();
    assert!(node.upgrade().is_none());
    s.refresh_workspace(&mut view);
    assert!(view.locked && view.rows.is_empty() && view.essentials.is_empty());
}
#[test]
fn the_live_page_can_follow_its_folder_or_leave_essentials() {
    let dir = tempfile::tempdir().unwrap();
    let s = Session::desktop(dir.path(), None).unwrap();
    let home = HOME.to_string();
    let away = s.create_space("Travel".into()).unwrap();
    let folder = s
        .perform(Action::NewFolder, home.clone(), "Notes".into())
        .unwrap();
    let tab = s
        .open_url(home.clone(), "https://itinerary.test".into())
        .unwrap()
        .id;
    s.relocate(tab.clone(), DropTarget::Inside, folder.clone())
        .unwrap();
    let mut side = full(&s);
    let shown = Some(tab.clone());
    s.relocate(folder.clone(), DropTarget::Space, away.clone())
        .unwrap();
    let patch = s.page_workspace_patch(home.clone(), side.cursor.clone(), shown.clone());
    assert!(patch.runs.is_empty());
    assert_eq!(patch.fresh.space_id, away);
    assert_eq!(patch.fresh.rows[1].id, tab);
    // Browsing another page or reviewing a group must not follow the move.
    s.refresh_page_workspace(&mut side, Some(folder));
    assert_eq!(side.space_id, home);
    assert!(side.rows.is_empty());
    s.refresh_page_workspace(&mut side, shown.clone());
    assert_eq!(side.space_id, away);
    s.relocate(tab.clone(), DropTarget::Essentials, String::new())
        .unwrap();
    s.refresh_page_workspace(&mut side, shown.clone());
    assert_eq!(side.space_id, away);
    assert_eq!(side.essentials[0].id, tab);
    s.relocate(tab.clone(), DropTarget::Space, home.clone())
        .unwrap();
    s.refresh_page_workspace(&mut side, shown.clone());
    assert_eq!(side.space_id, home);
    assert_eq!(side.rows[0].id, tab);
    s.lock().unwrap();
    let patch = s.page_workspace_patch(away, side.cursor, shown);
    assert!(patch.fresh.locked && patch.fresh.rows.is_empty() && patch.runs.is_empty());
}

#[test]
fn copies_cannot_cross_profiles_even_with_the_same_ids() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let first = Session::desktop(a.path(), None).unwrap();
    let second = Session::desktop(b.path(), None).unwrap();
    library(&first, 5);
    library(&second, 5);
    let id = Id::from_u128(2).to_string();
    second
        .perform(Action::Rename, id, "Other profile".into())
        .unwrap();
    let mut view = full(&first);
    let _other = full(&second);
    second.refresh_workspace(&mut view);
    assert_eq!(view.rows[1].title, "Other profile");
    assert_eq!(view.rows, second.sidebar().rows);
    first.refresh_workspace(&mut view);
    assert_eq!(view.rows, first.sidebar().rows);
}
