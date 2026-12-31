use super::*;
use crate::{Action, DropTarget, LocalReview};
use mellow_model::Id;

fn review(core: &Session, choice: u32) -> LocalReview {
    let list = core.review_local_tabs().unwrap();
    core.select_local_tabs(list.ticket, choice).unwrap()
}

#[cfg(unix)]
#[test]
fn an_aliased_profile_directory_does_not_authorize_an_aliased_database() {
    use std::os::unix::fs::symlink;
    let root = tempdir().unwrap();
    let (_service, setup) = server(root.path());
    // On Apple systems a path under /var can actually live under /private/var.
    let alias = root.path().join("alias");
    let profile = root.path().join("ordinary");
    fs::create_dir(&profile).unwrap();
    symlink(&profile, &alias).unwrap();
    let local = Session::managed(&alias, Arc::new(MemoryStore::default())).unwrap();
    let file = local.files.database();
    let linked = start(&local, &setup);
    drop(local);
    linked.read_offline_tabs().unwrap();
    let original = profile.join("original.sqlite");
    fs::rename(&file, &original).unwrap();
    symlink(&original, &file).unwrap();
    assert!(matches!(
        linked.read_offline_tabs(),
        Err(LabError::LocalProfile)
    ));
}

#[test]
fn copying_a_local_space_preserves_structure_without_promoting_other_data() {
    let root = tempdir().unwrap();
    let (_service, setup) = server(root.path());
    let keys = Arc::new(MemoryStore::default());
    let open = |who: &str| Session::managed(&root.path().join(who), keys.clone()).unwrap();
    let local = open("a");
    let space = local.sidebar().space_id;
    local
        .perform(Action::SpaceEngine, space.clone(), "Gecko".into())
        .unwrap();
    let folder = local
        .perform(Action::NewFolder, space.clone(), "Research".into())
        .unwrap();
    let inner = local
        .perform(Action::NewFolder, space.clone(), "Weekend".into())
        .unwrap();
    local
        .relocate(inner.clone(), DropTarget::Inside, folder)
        .unwrap();
    let one = local
        .open_in_folder(
            space.clone(),
            inner.clone(),
            "https://first.test/sheet?year=2026#fall".into(),
        )
        .unwrap();
    let two = local
        .open_in_folder(space.clone(), inner.clone(), "https://second.test/".into())
        .unwrap();
    local
        .perform(Action::Rename, one.id.clone(), "Notebook".into())
        .unwrap();
    local
        .perform(Action::TabEngine, two.id.clone(), "Chromium".into())
        .unwrap();
    local
        .split_tabs(one.id.clone(), two.id.clone(), true)
        .unwrap();
    let layout = local.layout(one.id.clone()).unwrap();
    local
        .set_divider(
            layout.grid_id.clone(),
            layout.revision,
            layout.dividers[0].id.clone(),
            42,
            true,
        )
        .unwrap();
    let quick = local
        .open_url(space.clone(), "https://map.test/".into())
        .unwrap();
    local
        .relocate(quick.id, DropTarget::Essentials, String::new())
        .unwrap();
    let other = local.create_space("Later".into()).unwrap();
    local.open_url(other, "https://later.test/".into()).unwrap();
    let closed = local
        .open_url(space, "https://closed.test/".into())
        .unwrap();
    local.close_tab(closed.id).unwrap();
    let isolated = local.create_isolated("Separate".into()).unwrap();
    isolated
        .open_url(String::new(), "https://separate.test/".into())
        .unwrap();
    let locked = local
        .create_protected(
            local.begin_protected().unwrap(),
            "the white cliffs behind us".into(),
        )
        .unwrap();
    locked
        .open_url(String::new(), "https://protected.test/".into())
        .unwrap();
    locked.lock().unwrap();
    drop((locked, isolated));
    let linked = start(&local, &setup);
    assert!(matches!(
        linked.review_local_tabs(),
        Err(LabError::LocalProfile)
    ));
    let file = local.files.database();
    drop(local);
    let unchanged = fs::read(&file).unwrap();
    let peer = pair_to(&linked, &open("b"));
    linked.set_online(false);
    wait_for("pause before copying", || !linked.sidebar().connected);
    let list = linked.review_local_tabs().unwrap();
    assert_eq!(
        list.groups
            .iter()
            .map(|g| g.name.as_str())
            .collect::<Vec<_>>(),
        ["Personal", "Later", "Essentials"]
    );
    let group = &list.groups[0];
    assert_eq!((group.tabs, group.folders, group.splits), (2, 2, 1));
    assert_eq!(group.engine, "Gecko");
    assert_eq!(group.destination, "Personal (local)");
    assert!(group.create_space);
    assert!(linked.select_local_tabs(list.ticket.clone(), 20).is_err());
    assert!(linked.confirm_local_tabs(list.ticket.clone()).is_err());
    let selected = linked.select_local_tabs(list.ticket.clone(), 0).unwrap();
    assert!(linked.confirm_local_tabs(list.ticket).is_err());
    assert_eq!(
        selected.items.iter().map(|r| r.depth).collect::<Vec<_>>(),
        [0, 1, 2, 2]
    );
    assert_eq!(selected.items[2].title, "Notebook");
    assert_eq!(
        selected.items[2].url,
        "https://first.test/sheet?year=2026#fall"
    );
    assert_eq!(selected.items[3].engine, "Chromium");
    assert_eq!(selected.items[2].split, 1);
    assert_eq!(selected.items[3].split, 1);
    assert_eq!(linked.sidebar().spaces.len(), 1);
    let next = linked.confirm_local_tabs(selected.ticket.clone()).unwrap();
    assert!(linked.confirm_local_tabs(selected.ticket).is_err());
    assert_eq!(linked.sidebar().spaces.len(), 2);
    assert_eq!(linked.sidebar().pending, 7);
    assert_eq!(peer.sidebar().spaces.len(), 1);
    let side = linked.workspace(next.clone());
    assert_eq!(side.space_engine, "Gecko");
    assert_eq!(side.global_engine, "Inherit");
    assert_eq!(side.rows[2].requested, "Gecko");
    assert_eq!(side.rows[3].tab_engine, "Chromium");
    assert!(side.rows[2].renamed);
    assert_ne!(side.rows[2].id, one.id);
    assert_ne!(side.rows[3].id, two.id);
    assert_ne!(side.rows[1].id, inner);
    assert_eq!(side.rows[3].parent_id, side.rows[1].id);
    let transferred = linked.layout(side.rows[2].id.clone()).unwrap();
    assert_eq!(transferred.dividers[0].first_percent, 42);
    assert_ne!(transferred.dividers[0].id, layout.dividers[0].id);
    assert_ne!(transferred.grid_id, layout.grid_id);
    assert_eq!(transferred.panes.len(), 2);
    assert!(side.essentials.is_empty() && linked.recent().is_empty());
    assert!(linked.isolated_spaces().is_empty() && linked.protected_spaces().is_empty());
    assert!(linked.before_import(String::new()).unwrap().is_none());
    assert_eq!(fs::read(&file).unwrap(), unchanged);
    drop(linked);
    let linked = open("a");
    wait_for("copied layout reaches remote", || {
        peer.workspace(next.clone())
            .rows
            .iter()
            .filter(|r| r.split)
            .count()
            == 2
            && linked.sidebar().pending == 0
    });
    let remote = peer.workspace(next.clone());
    assert_eq!(remote.rows[2].id, side.rows[2].id);
    assert_eq!(remote.space_engine, "Gecko");
    assert!(remote.essentials.is_empty() && peer.recent().is_empty());
    assert_eq!(peer.find_tabs(String::new(), ".test".into(), 20).len(), 2);
    let list = linked.review_local_tabs().unwrap();
    assert_eq!(list.groups[0].skipped, 4);
    assert!(linked.select_local_tabs(list.ticket.clone(), 0).is_err());
    let tiles = linked.select_local_tabs(list.ticket, 2).unwrap();
    assert!(tiles.group.essentials);
    assert!(linked.confirm_local_tabs(tiles.ticket).unwrap().is_empty());
    wait_for("approved Essentials only", || {
        peer.sidebar().essentials.len() == 1
    });
    assert_eq!(peer.sidebar().essentials[0].host, "map.test");
    assert!(peer.sidebar().rows.is_empty());
    assert!(peer.isolated_spaces().is_empty() && peer.protected_spaces().is_empty());
    assert_eq!(fs::read(&file).unwrap(), unchanged);
}

#[test]
fn consent_expires_after_cancel_lock_profile_switch_or_concurrent_edit() {
    let root = tempdir().unwrap();
    let (_service, setup) = server(root.path());
    let keys = Arc::new(MemoryStore::default());
    let dir = root.path().join("a");
    let initial = Session::managed(&dir, keys.clone()).unwrap();
    initial
        .open_url(String::new(), "https://first.test".into())
        .unwrap();
    let linked = start(&initial, &setup);
    drop(initial);
    let old = review(&linked, 0);
    linked.cancel_local_tabs(old.ticket.clone());
    assert!(linked.confirm_local_tabs(old.ticket).is_err());
    let stale = review(&linked, 0);
    linked.lock().unwrap();
    linked.unlock().unwrap();
    assert!(linked.confirm_local_tabs(stale.ticket).is_err());
    let stale = review(&linked, 0);
    linked
        .open_url(String::new(), "https://shared.test".into())
        .unwrap();
    assert!(matches!(
        linked.confirm_local_tabs(stale.ticket),
        Err(LabError::LocalChanged)
    ));
    let stale = review(&linked, 0);
    let local = linked.switch_profile().unwrap();
    assert!(!local.can_copy_local_tabs());
    assert!(linked.local_copy.lock().unwrap().is_none());
    assert!(linked.confirm_local_tabs(stale.ticket).is_err());
    assert_eq!(linked.sidebar().spaces.len(), 1);
    drop(local);
    drop(linked);
    let local = Session::managed(&dir, keys.clone()).unwrap();
    let linked = local.switch_profile().unwrap();
    drop(local);
    let replaced = review(&linked, 0);
    let again = review(&linked, 0);
    linked.cancel_local_tabs(replaced.ticket);
    // Another writer added a tab between review and confirmation.
    let identity = linked
        .files
        .storage
        .load(&dir.join("local.mellow.json"), false, false)
        .unwrap()
        .profile;
    let mut original = mellow_sync::Replica::open(
        &dir.join(format!("{}.sqlite", identity.binding.device)),
        identity.binding,
        mellow_sync::Key::decode(&identity.key).unwrap(),
    )
    .unwrap();
    original
        .local(mellow_model::Command::Open {
            id: Id::new_v4(),
            title: "Later".into(),
            url: "https://second.test/".into(),
            at: mellow_model::Placement::end(mellow_model::HOME),
        })
        .unwrap();
    drop(original);
    assert!(matches!(
        linked.confirm_local_tabs(again.ticket),
        Err(LabError::LocalChanged)
    ));
    assert_eq!(linked.sidebar().spaces.len(), 1);
    let current = review(&linked, 0);
    assert_eq!(current.group.tabs, 2);
    let id = linked.confirm_local_tabs(current.ticket).unwrap();
    assert_ne!(id, Id::nil().to_string());
    assert_eq!(linked.workspace(id).rows.len(), 2);
}

#[test]
fn file_based_pairing_cannot_offer_a_local_copy() {
    let root = tempdir().unwrap();
    let dir = root.path().join("local");
    let keys = Arc::new(MemoryStore::default());
    let initial = Session::managed(&dir, keys).unwrap();
    let other = Session::desktop(&root.path().join("trial"), None).unwrap();
    let mut profile = other.device_profile().unwrap();
    profile.token = "x".repeat(43);
    let fake = initial
        .pair_profile(serde_json::to_vec(&profile).unwrap())
        .unwrap();
    assert!(!fake.can_copy_local_tabs());
    assert!(matches!(
        fake.review_local_tabs(),
        Err(LabError::LocalProfile)
    ));
}
#[test]
fn repeat_adds_only_new_tabs_in_surviving_folders_and_never_undoes_a_close() {
    let dir = tempdir().unwrap();
    let (_service, setup) = server(dir.path());
    let keys = Arc::new(MemoryStore::default());
    let open = || Session::managed(&dir.path().join("a"), keys.clone()).unwrap();
    let local = open();
    let home = local.sidebar().space_id;
    let folder = local
        .perform(Action::NewFolder, home.clone(), "Survey".into())
        .unwrap();
    let add = |core: &Session, host: &str| {
        core.open_in_folder(
            home.clone(),
            folder.clone(),
            format!("https://{host}.test/"),
        )
        .unwrap()
    };
    add(&local, "early");
    let linked = start(&local, &setup);
    drop(local);
    let initial = linked
        .confirm_local_tabs(review(&linked, 0).ticket)
        .unwrap();
    let previous = linked.workspace(initial.clone());
    let copied_folder = previous.rows[0].id.clone();
    linked.close_tab(previous.rows[1].id.clone()).unwrap();
    linked
        .rename_space(initial.clone(), "Atlas".into())
        .unwrap();
    linked
        .perform(Action::Rename, copied_folder.clone(), "Notes".into())
        .unwrap();
    let local = linked.switch_profile().unwrap();
    drop(linked);
    add(&local, "new");
    let linked = local.switch_profile().unwrap();
    drop(local);
    let next = review(&linked, 0);
    assert_eq!(next.group.destination, "Atlas");
    assert!(!next.group.create_space);
    assert_eq!(
        (next.group.tabs, next.group.folders, next.group.skipped),
        (1, 0, 2)
    );
    assert_eq!(next.items[0].parent, "Notes");
    assert_eq!(next.items[0].url, "https://new.test/");
    assert_eq!(linked.confirm_local_tabs(next.ticket).unwrap(), initial);
    let result = linked.workspace(initial.clone());
    assert_eq!(result.rows.len(), 2);
    assert_eq!(result.rows[1].parent_id, copied_folder);
    assert_eq!(result.rows[1].host, "new.test");
    // A folder moved to another Space is not an implicit authorization to
    // send further addresses to that new destination.
    let other = linked.create_space("Other".into()).unwrap();
    linked
        .relocate(copied_folder.clone(), DropTarget::Space, other.clone())
        .unwrap();
    let local = linked.switch_profile().unwrap();
    drop(linked);
    add(&local, "private");
    let linked = local.switch_profile().unwrap();
    drop(local);
    let list = linked.review_local_tabs().unwrap();
    assert_eq!(list.groups[0].skipped, 4);
    assert!(linked.select_local_tabs(list.ticket, 0).is_err());
    assert_eq!(linked.workspace(other).rows.len(), 2);
    assert!(linked.workspace(initial.clone()).rows.is_empty());
    linked.remove_space(initial).unwrap();
    drop(linked);
    let linked = open();
    let list = linked.review_local_tabs().unwrap();
    assert_eq!(list.groups[0].tabs, 0);
    assert!(list.groups[0].destination.is_empty());
    assert!(linked.select_local_tabs(list.ticket, 0).is_err());
    assert_eq!(linked.sidebar().spaces.len(), 2);
    assert!(
        linked
            .find_tabs(String::new(), "private".into(), 10)
            .is_empty()
    );
}
