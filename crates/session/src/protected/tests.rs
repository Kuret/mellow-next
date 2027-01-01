use super::Access;
use crate::peers::{paired, wait_for};
use crate::{Action, DropTarget, Key, LabError, Session, read_profile};
use mellow_sync::Replica;
use std::{fs, path::Path, sync::Arc};
use tempfile::tempdir;

const PASSWORD: &str = "private synthetic river test phrase";
const NAME: &str = "Orchard hidden window";
const LINK: &str = "https://private-window.test/unsaved";

pub(super) fn scan(dir: &Path) {
    scan_for(dir, &[PASSWORD, NAME, LINK, "private-window.test"]);
}

pub(crate) fn scan_for(dir: &Path, markers: &[&str]) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            scan_for(&path, markers);
        } else {
            let bytes = match crate::tests::profile_bytes(&path) {
                Ok(bytes) => bytes,
                // The last SQLite connection may unlink its transient files
                // between read_dir and read as the sync task shuts down. The
                // list store renames a file when it is complete.
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound && {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        name.starts_with(".tmp")
                            || ["-wal", "-shm", "-journal"]
                                .iter()
                                .any(|s| name.ends_with(s))
                    } =>
                {
                    continue;
                }
                Err(e) => panic!("Cannot inspect {}: {e}", path.display()),
            };
            for text in markers {
                assert!(
                    !bytes.windows(text.len()).any(|p| p == text.as_bytes()),
                    "{path:?}"
                );
            }
        }
    }
}

#[test]
fn protected_history_and_live_tabs_stay_sealed_in_a_managed_profile() {
    use crate::storage::tests::MemoryStore;

    const HISTORY: &str = "https://prior-visit.test/old-path";
    const OLD: &str = "Earlier orchard visit";
    const CURRENT: &str = "Latest orchard notes";
    let dir = tempdir().unwrap();
    let device = Arc::new(MemoryStore::default());
    let open = || Session::managed(dir.path(), device.clone()).unwrap();
    let root = open();
    let child = root
        .create_named_protected(
            root.begin_protected().unwrap(),
            NAME.into(),
            PASSWORD.into(),
        )
        .unwrap();
    let id = root.protected_spaces()[0].id.clone();
    let tab = child.open_url(String::new(), HISTORY.into()).unwrap();
    child
        .perform(Action::Rename, tab.id.clone(), OLD.into())
        .unwrap();
    child
        .remember_visit(tab.id.clone(), tab.navigation_id.clone())
        .unwrap();
    child
        .navigate(tab.id.clone(), tab.navigation_id, LINK.into())
        .unwrap();
    child
        .perform(Action::Rename, tab.id.clone(), CURRENT.into())
        .unwrap();
    let check = |space: &Session| {
        let rows = space.sidebar().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, tab.id);
        assert_eq!(rows[0].title, CURRENT);
        assert_eq!(rows[0].url, LINK);
        let history = space.recent();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].title, OLD);
        assert_eq!(history[0].url, HISTORY);
    };
    check(&child);
    let inspect = || {
        scan_for(
            dir.path(),
            &[
                PASSWORD,
                NAME,
                OLD,
                CURRENT,
                "prior-visit.test",
                "old-path",
                "private-window.test",
                "unsaved",
            ],
        );
    };
    // Include SQLite's live write-ahead log before closing the profile.
    let database = child.files.database();
    assert!(database.is_file());
    assert!(
        fs::metadata(database.with_extension("sqlite-wal"))
            .unwrap()
            .len()
            > 0
    );
    inspect();
    root.lock_protected_spaces().unwrap();
    assert!(child.sidebar().locked && child.sidebar().rows.is_empty());
    assert!(child.recent().is_empty() && root.recent().is_empty());
    inspect();
    drop((child, root));
    inspect();
    let root = open();
    assert!(root.sidebar().rows.is_empty() && root.recent().is_empty());
    assert_eq!(root.protected_spaces()[0].label, "Protected Space 1");
    check(&unlock(&root, &id).unwrap());
}

pub(crate) fn new_space(root: &Session) -> Arc<Session> {
    root.create_protected(root.begin_protected().unwrap(), PASSWORD.into())
        .unwrap()
}

pub(crate) fn unlock(root: &Session, id: &str) -> Result<Arc<Session>, LabError> {
    root.open_protected(root.begin_protected().unwrap(), id.into(), PASSWORD.into())
}

#[test]
fn one_time_tickets_and_separate_storage_survive_restart_without_a_password_bypass() {
    let dir = tempdir().unwrap();
    let local = Session::desktop(dir.path(), None).unwrap();
    let cancelled = local.begin_protected().unwrap();
    local.lock_protected_spaces().unwrap();
    assert!(matches!(
        local.create_protected(cancelled, PASSWORD.into()),
        Err(LabError::Locked)
    ));
    assert!(matches!(
        local.create_protected(local.begin_protected().unwrap(), "too short".into()),
        Err(LabError::PasswordLength)
    ));
    assert!(local.protected_spaces().is_empty());
    assert!(matches!(
        local.create_named_protected(
            local.begin_protected().unwrap(),
            "x".repeat(129),
            PASSWORD.into()
        ),
        Err(LabError::LongSpace)
    ));
    assert!(local.protected_spaces().is_empty());
    let first = local.begin_protected().unwrap();
    let child = local
        .create_named_protected(first.clone(), format!("  {NAME}  "), PASSWORD.into())
        .unwrap();
    assert_eq!(local.protected_spaces()[0].label, "Protected Space 1");
    assert_eq!(child.sidebar().space_name, NAME);
    assert!(local.isolated_spaces().is_empty());
    assert!(matches!(
        local.create_protected(first, PASSWORD.into()),
        Err(LabError::Locked)
    ));
    let id = local.protected_spaces().remove(0).id;
    assert!(!local.is_protected() && child.is_protected() && child.protected_active());
    assert!(!child.has_trial() && child.protected_spaces().is_empty());
    assert!(child.begin_protected().is_err() && child.create_space("Nested".into()).is_err());
    assert!(child.review_zen(vec![]).is_err() && child.page(false).is_err());
    let v = child.open_url(String::new(), LINK.into()).unwrap();
    child.remember_visit(v.id.clone(), v.navigation_id).unwrap();
    child
        .relocate(v.id.clone(), DropTarget::Essentials, String::new())
        .unwrap();
    assert!(local.sidebar().rows.is_empty() && local.sidebar().essentials.is_empty());
    assert!(
        local.recent().is_empty()
            && local
                .find_tabs(String::new(), "private".into(), 9)
                .is_empty()
    );
    let binding = child.files.binding;
    let db = child
        .files
        .directory
        .join(format!("{}.sqlite", binding.device));
    assert!(!child.files.directory.join("local.mellow.json").exists());
    let master = read_profile(&local.files.source).unwrap();
    local.lock().unwrap();
    assert!(child.sidebar().locked && child.sidebar().essentials.is_empty());
    assert!(child.recent().is_empty() && child.current_visit(v.id.clone()).is_none());
    assert!(child.unlock().is_err() && !child.protected_input());
    assert!(local.protected_spaces().is_empty());
    local.unlock().unwrap();
    assert!(child.sidebar().locked && !child.protected_active());
    assert!(matches!(unlock(&local, &id), Err(LabError::SpaceBusy)));
    drop(child);
    drop(local);
    assert!(Replica::open(&db, binding, Key::decode(&master.key).unwrap()).is_err());
    let local = Session::desktop(dir.path(), None).unwrap();
    assert_eq!(local.protected_spaces().len(), 1);
    let wrong = local.open_protected(
        local.begin_protected().unwrap(),
        id.clone(),
        "different synthetic phrase".into(),
    );
    assert!(matches!(wrong, Err(LabError::SpacePassword)));
    let reopened = unlock(&local, &id).unwrap();
    assert_eq!(reopened.sidebar().space_name, NAME);
    assert_eq!(reopened.sidebar().essentials[0].id, v.id);
    assert_eq!(reopened.recent()[0].url, LINK);
    drop(local);
    assert!(!reopened.protected_active() && reopened.sidebar().locked);
    drop(reopened);
    scan(dir.path());
}

#[test]
fn handoff_notifies_locked_streams_without_changing_their_access() {
    let dir = tempdir().unwrap();
    let (_service, task, a, _b) = paired(dir.path());
    let child = new_space(&a);
    child.lock().unwrap();
    wait_for("the locked stream", || {
        a.sidebar().connected
            && child.client.snapshot().connection == mellow_sync::Connection::Connected
    });
    let parent_changes = a.client.subscribe();
    let child_changes = child.client.subscribe();
    a.network_changed();
    wait_for("both streams to reconnect", || {
        parent_changes.has_changed().unwrap()
            && child_changes.has_changed().unwrap()
            && a.sidebar().connected
            && child.client.snapshot().connection == mellow_sync::Connection::Connected
    });
    a.resume_sync();
    assert!(child.client.snapshot().model.is_none());
    assert!(!child.protected_active());

    a.set_online(false);
    wait_for("both streams to disconnect", || {
        !a.sidebar().connected
            && child.client.snapshot().connection == mellow_sync::Connection::Offline
    });
    a.network_changed();
    a.resume_sync();
    assert!(!a.client.network_enabled() && !child.client.network_enabled());
    assert!(child.client.snapshot().model.is_none());
    task.abort();
}

#[test]
fn two_paired_devices_keep_locked_pages_out_of_the_ordinary_model() {
    let dir = tempdir().unwrap();
    let (service, task, a, b) = paired(dir.path());
    a.set_online(false);
    wait_for("the laptop to disconnect", || !a.sidebar().connected);
    let x = new_space(&a);
    x.rename_space(String::new(), NAME.into()).unwrap();
    x.open_url(String::new(), LINK.into()).unwrap();
    assert!(!x.sidebar().connected && b.protected_spaces().is_empty());
    a.set_online(true);
    wait_for("the password prompt", || b.protected_spaces().len() == 1);
    let id = b.protected_spaces().remove(0).id;
    let phone = dir.path().join("phone");
    drop(b);
    let b = Session::desktop(&phone, None).unwrap();
    // Being listed in the directory is insufficient on a new device.
    assert!(b.directory().unwrap().children.is_empty());
    assert!(!phone.join("spaces").exists());
    let y = unlock(&b, &id).unwrap();
    wait_for("the encrypted page", || y.sidebar().rows.len() == 1);
    assert_eq!(y.sidebar().space_name, NAME);
    assert!(y.recent().is_empty() && b.recent().is_empty());
    y.lock().unwrap();
    assert!(y.sidebar().locked && !y.protected_active());
    let y_received = || y.client.snapshot().received;
    let locked_at = y_received();
    x.perform(Action::NewFolder, String::new(), "New folder".into())
        .unwrap();
    a.open_url(String::new(), "https://ordinary.test/".into())
        .unwrap();
    wait_for("delivery while locked", || {
        y_received() > locked_at && b.sidebar().rows.len() == 1
    });
    assert!(y.sidebar().rows.is_empty() && !y.protected_input());
    assert_eq!(b.sidebar().rows[0].host, "ordinary.test");
    assert!(b.find_tabs(String::new(), "private".into(), 9).is_empty());
    assert!(y.client.snapshot().applied < y_received());
    drop(y);
    let restored = unlock(&b, &id).unwrap();
    assert_eq!(restored.sidebar().rows.len(), 2);
    b.set_online(false);
    wait_for("the phone to disconnect", || !restored.sidebar().connected);
    restored
        .perform(Action::NewFolder, String::new(), "Offline folder".into())
        .unwrap();
    let applied = restored.client.snapshot().applied;
    assert_eq!(restored.client.snapshot().pending, 1);
    b.lock_protected_spaces().unwrap();
    assert!(!restored.protected_active() && x.protected_active());
    drop((restored, b));

    let b = Session::desktop(&phone, None).unwrap();
    let stream = id.parse::<mellow_model::Id>().unwrap();
    let cold = || b.directory().unwrap().children[&stream].client.snapshot();
    assert!(cold().model.is_none());
    x.perform(Action::NewFolder, String::new(), "While asleep".into())
        .unwrap();
    wait_for("cold delivery", || {
        cold().received > applied && b.sidebar().connected
    });
    let snapshot = cold();
    assert!(snapshot.model.is_none() && snapshot.applied == applied && snapshot.pending == 1);
    assert_eq!(x.sidebar().rows.len(), 3);
    assert!(b.find_tabs(String::new(), "private".into(), 9).is_empty());
    let restored = unlock(&b, &id).unwrap();
    assert_eq!(restored.sidebar().rows.len(), 4);
    wait_for("authenticated offline replay", || {
        x.sidebar().rows.len() == 4 && cold().pending == 0
    });
    assert!(matches!(&x.access, Access::Protected(_)));
    assert_eq!(a.sidebar().rows.len(), 1);
    let path = restored.files.database();
    drop((restored, x, a, b));
    let damaged = b"unreadable child journal";
    fs::write(&path, damaged).unwrap();
    let b = Session::desktop(&phone, None).unwrap();
    assert!(b.directory().unwrap().children.is_empty());
    assert_eq!(b.sidebar().rows[0].host, "ordinary.test");
    assert!(matches!(unlock(&b, &id), Err(LabError::Save)));
    assert_eq!(fs::read(path).unwrap(), damaged);
    drop(b);
    task.abort();
    drop(service);
    scan(dir.path());
}
#[test]
fn isolated_spaces_keep_history_essentials_and_closed_tabs_in_their_own_partition() {
    let dir = tempdir().unwrap();
    let local = Session::desktop(dir.path(), None).unwrap();
    assert!(!local.is_isolated() && local.isolated_id().is_none());
    assert!(matches!(
        local.create_isolated(" ".into()),
        Err(LabError::Name)
    ));
    let work = local.create_isolated(NAME.into()).unwrap();
    let id = work.isolated_id().unwrap();
    let hobby = local.create_isolated("Hobby".into()).unwrap();
    assert!(work.is_isolated() && !work.is_protected());
    assert!(work.isolated_spaces().is_empty() && local.protected_spaces().is_empty());
    assert_eq!(local.isolated_spaces()[0].label, NAME);
    assert!(work.create_isolated("Nested".into()).is_err());
    assert!(work.create_space("Nested".into()).is_err());
    assert!(work.begin_protected().is_err() && work.page(false).is_err());
    assert!(work.review_zen(vec![]).is_err() && !work.has_trial());
    assert!(matches!(
        local.open_isolated(id.clone()),
        Err(LabError::SpaceBusy)
    ));
    assert!(matches!(unlock(&local, &id), Err(LabError::Space)));
    let protected = new_space(&local);
    let secure = local.protected_spaces()[0].id.clone();
    assert!(protected.is_isolated() && protected.is_protected());
    assert_eq!(local.protected_spaces()[0].label, "Protected Space 1");
    assert_eq!(local.isolated_spaces().len(), 2);
    assert_eq!(local.partition_id(), None);
    assert_eq!(work.partition_id(), Some(id.clone()));
    assert_eq!(protected.partition_id(), Some(secure.clone()));
    assert_eq!(protected.isolated_id(), None);
    let expired = local.begin_protected().unwrap();
    let pending = local.begin_protected().unwrap();
    local.cancel_protected(expired).unwrap();
    assert!(local.check_attempt(&pending).is_ok());
    local.cancel_protected(pending.clone()).unwrap();
    assert!(local.check_attempt(&pending).is_err());
    assert!(protected.protected_active());
    assert!(matches!(local.open_isolated(secure), Err(LabError::Space)));
    let v = work.open_url(String::new(), LINK.into()).unwrap();
    work.remember_visit(v.id.clone(), v.navigation_id).unwrap();
    work.relocate(v.id.clone(), DropTarget::Essentials, String::new())
        .unwrap();
    let draft = work
        .open_url(String::new(), "https://work-only.test".into())
        .unwrap();
    work.close_tab(draft.id).unwrap();
    for other in [&local, &hobby, &protected] {
        assert!(other.sidebar().essentials.is_empty() && other.recent().is_empty());
        assert!(
            other
                .find_tabs(String::new(), "private".into(), 9)
                .is_empty()
        );
        assert!(other.current_visit(v.id.clone()).is_none());
        assert!(other.reopen(String::new()).is_err());
    }
    local.lock_protected_spaces().unwrap();
    assert!(protected.sidebar().locked && !work.sidebar().locked);
    assert!(hobby.recent().is_empty());
    local.lock().unwrap();
    assert!(local.isolated_spaces().is_empty() && work.sidebar().locked && hobby.sidebar().locked);
    assert!(work.unlock().is_err());
    local.unlock().unwrap();
    assert!(matches!(
        local.open_isolated(id.clone()),
        Err(LabError::SpaceBusy)
    ));
    drop(work);
    let work = local.open_isolated(id.clone()).unwrap();
    assert_eq!(work.sidebar().essentials[0].id, v.id);
    drop((protected, hobby, work, local));
    let local = Session::desktop(dir.path(), None).unwrap();
    assert_eq!(local.isolated_spaces()[0].label, NAME);
    let work = local.open_isolated(id).unwrap();
    assert_eq!(work.sidebar().essentials[0].url, LINK);
    assert_eq!(work.recent()[0].url, LINK);
    assert_eq!(
        work.reopen(String::new()).unwrap().url,
        "https://work-only.test/"
    );
    drop(local);
    assert!(work.sidebar().locked && work.recent().is_empty());
    scan(dir.path());
}

#[test]
fn isolated_tabs_report_an_unreachable_relay_before_the_first_sync() {
    let dir = tempdir().unwrap();
    let (service, task, a, b) = paired(dir.path());
    let endpoint = read_profile(&a.files.source).unwrap().endpoint.clone();
    let address = endpoint
        .strip_prefix("ws://")
        .unwrap()
        .strip_suffix("/v1/live")
        .unwrap();
    drop((a, b));
    task.abort();
    drop(service);

    let root = Session::desktop(&dir.path().join("laptop"), None).unwrap();
    wait_for("the first missed connection", || {
        root.sync_details().contains("Couldn’t reach")
    });
    let child = root.create_isolated(NAME.into()).unwrap();
    child.open_url(String::new(), LINK.into()).unwrap();
    wait_for("the isolated Space to report the failed connection", || {
        child.sidebar().status == "Reconnecting"
    });
    assert!(child.sync_details().contains("Couldn’t reach"));
    assert!(child.sync_details().contains("No server response"));
    assert!(child.sidebar().pending > 0);

    let service = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service
        .block_on(tokio::net::TcpListener::bind(address))
        .unwrap();
    let relay = mellow_relay::Log::open(&dir.path().join("relay.sqlite")).unwrap();
    let task = service.spawn(async move {
        axum::serve(listener, mellow_relay::router(relay))
            .await
            .unwrap();
    });
    root.network_changed();
    wait_for("the isolated edit to reach the restored connection", || {
        child.sidebar().status == "Live" && child.sidebar().pending == 0
    });
    assert!(child.sync_details().contains("Server responded"));
    assert!(!child.sync_details().contains("Couldn’t reach"));
    assert_eq!(child.sidebar().rows[0].url, LINK);
    task.abort();
}

#[test]
fn isolated_replicas_sync_without_a_password_or_an_ordinary_copy() {
    let dir = tempdir().unwrap();
    let (service, task, a, b) = paired(dir.path());
    a.set_online(false);
    wait_for("the laptop to disconnect", || !a.sidebar().connected);
    let x = a.create_isolated(NAME.into()).unwrap();
    let id = x.isolated_id().unwrap();
    x.open_url(String::new(), LINK.into()).unwrap();
    assert!(!x.sidebar().connected && b.isolated_spaces().is_empty());
    a.set_online(true);
    wait_for("a directory entry", || b.isolated_spaces().len() == 1);
    let record = b.isolated_spaces().remove(0);
    assert_eq!(record.id, id);
    assert_eq!(record.label, "Isolated Space 1");
    assert!(!dir.path().join("phone/spaces").exists());
    let y = b.open_isolated(id.clone()).unwrap();
    wait_for("isolated tab", || y.sidebar().rows.len() == 1);
    assert_ne!(a.mobile_site_id().unwrap(), b.mobile_site_id().unwrap());
    assert_ne!(x.mobile_site_id().unwrap(), y.mobile_site_id().unwrap());
    assert_eq!(b.isolated_spaces()[0].label, NAME);
    assert_eq!(y.sidebar().rows[0].url, LINK);
    let tab = y.sidebar().rows[0].id.clone();
    let before = y.revision();
    a.perform(Action::GlobalEngine, "".into(), "Chromium".into())
        .unwrap();
    wait_for("the vault default in the isolated Space", || {
        y.sidebar().rows[0].requested == "Chromium"
    });
    assert_ne!(before, y.revision());
    y.perform(Action::SpaceEngine, "".into(), "Gecko".into())
        .unwrap();
    y.perform(Action::GlobalEngine, tab.clone(), "WebKit".into())
        .unwrap();
    wait_for("the global edit to reach the other device", || {
        x.sidebar().rows[0].requested == "Gecko" && a.sidebar().global_engine == "WebKit"
    });
    assert_eq!(x.sidebar().global_engine, "WebKit");
    assert!(
        x.client
            .snapshot()
            .model
            .as_ref()
            .unwrap()
            .global
            .value
            .is_none()
    );
    x.perform(Action::TabEngine, tab.clone(), "Chromium".into())
        .unwrap();
    wait_for("a tab override to outrank both defaults", || {
        y.sidebar().rows[0].requested == "Chromium"
    });
    b.set_online(false);
    wait_for("the phone to disconnect", || !y.sidebar().connected);
    y.rename_space(String::new(), "Second office".into())
        .unwrap();
    drop((y, b));
    let b = Session::desktop(&dir.path().join("phone"), None).unwrap();
    wait_for("previously visited Space to catch up", || {
        x.sidebar().space_name == "Second office"
    });
    assert_eq!(b.isolated_spaces()[0].label, "Second office");
    assert!(a.sidebar().rows.is_empty() && b.sidebar().rows.is_empty());
    assert!(a.protected_spaces().is_empty() && b.protected_spaces().is_empty());
    let y = b.open_isolated(id).unwrap();
    assert_eq!(y.sidebar().rows[0].url, LINK);
    assert!(y.recent().is_empty());
    drop((a, b, x, y));
    task.abort();
    drop(service);
    scan(dir.path());
}
#[test]
fn fresh_partitions_inherit_local_history_policy_but_never_the_parent_selection() {
    let dir = tempdir().unwrap();
    let local = Session::desktop(dir.path(), None).unwrap();
    let space = local.create_space("Travel".into()).unwrap();
    let selected_tab = local.open_url(space.clone(), LINK.into()).unwrap().id;
    local
        .save_preferences(crate::Preferences {
            appearance: "Dusk".into(),
            right_side: true,
            remember_history: false,
            space_id: space,
            selected_tab,
            ..Default::default()
        })
        .unwrap();
    let work = local.create_isolated(NAME.into()).unwrap();
    let id = work.isolated_id().unwrap();
    let mut prefs = work.preferences();
    assert!(prefs.right_side && !prefs.remember_history);
    assert_eq!(prefs.appearance, "Dusk");
    assert!(prefs.selected_tab.is_empty() && prefs.space_id.is_empty());
    let opened = work.open_url(String::new(), LINK.into()).unwrap();
    work.remember_visit(opened.id, opened.navigation_id)
        .unwrap();
    assert!(work.recent().is_empty());
    prefs.appearance = "Mist".into();
    work.save_preferences(prefs).unwrap();
    assert_eq!(local.preferences().appearance, "Dusk");
    drop((work, local));
    let local = Session::desktop(dir.path(), None).unwrap();
    let work = local.open_isolated(id).unwrap();
    assert_eq!(work.preferences().appearance, "Mist");
    assert!(!work.preferences().remember_history);
}
#[test]
fn the_space_row_lists_only_partitions_entered_in_this_window() {
    use crate::SpaceKind::*;
    let dir = tempdir().unwrap();
    let main = Session::desktop(dir.path(), None).unwrap();
    let reading = main.create_space("Reading".into()).unwrap();
    let work = main.create_isolated("Office".into()).unwrap();
    let unseen = main.create_isolated("Review".into()).unwrap();
    let private = new_space(&main);
    private.rename_space(String::new(), NAME.into()).unwrap();
    assert_eq!(main.open_spaces(vec![]).len(), 2);
    let mut ids = vec![
        private.partition_id().unwrap(),
        work.partition_id().unwrap(),
    ];
    ids.push(ids[0].clone());
    ids.push(reading.clone());
    let row = main.open_spaces(ids.clone());
    assert_eq!(
        row.iter().map(|s| s.kind).collect::<Vec<_>>(),
        [Ordinary, Ordinary, Isolated, Protected]
    );
    assert_eq!(row[1].id, reading);
    assert_eq!(row[2].label, "Office");
    assert_eq!(row[3].label, "Protected Space 1");
    assert!(
        row.iter()
            .all(|s| s.label != NAME && Some(&s.id) != unseen.partition_id().as_ref())
    );
    assert!(private.open_spaces(ids.clone()).is_empty());
    private.lock().unwrap();
    assert_eq!(main.open_spaces(ids.clone()).len(), 3);
    work.lock().unwrap();
    assert_eq!(main.open_spaces(ids.clone()).len(), 2);
    assert_eq!(main.isolated_spaces()[0].label, "Office");
    assert_eq!(main.directory().unwrap().isolated_labels.len(), 2);
    assert!(
        !main
            .directory()
            .unwrap()
            .isolated_labels
            .values()
            .any(|label| label == NAME)
    );
    main.lock().unwrap();
    assert!(main.directory().unwrap().isolated_labels.is_empty());
    assert!(main.open_spaces(ids).is_empty());
}
#[test]
fn a_child_cannot_hold_an_unlocked_sibling_after_the_owner_exits() {
    let dir = tempdir().unwrap();
    let root = Session::desktop(dir.path(), None).unwrap();
    let one = root.create_isolated("One".into()).unwrap();
    let two = new_space(&root);
    assert!(one.siblings.upgrade().is_some() && two.protected_active());
    drop(root);
    assert!(one.siblings.upgrade().is_none() && two.siblings.upgrade().is_none());
    assert!(one.sidebar().locked && two.sidebar().locked);
}

#[test]
fn pending_local_edits_show_syncing_until_relay_confirms_across_space_kinds() {
    use axum::{
        Router,
        extract::ws::{Message, WebSocketUpgrade},
        routing::get,
    };
    use mellow_sync::{Binding, Profile};
    use mellow_wire::{Entry, Id, Reply, Request, Stream};
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };
    use tokio::{net::TcpListener, runtime::Builder, sync::oneshot};

    let dir = tempdir().unwrap();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let hold = Arc::new(AtomicBool::new(false));
    let hold_server = hold.clone();
    let (withheld_tx, withheld) = mpsc::channel::<(Stream, oneshot::Sender<()>)>();
    let route = get(move |upgrade: WebSocketUpgrade| {
        let hold = hold_server.clone();
        let withheld = withheld_tx.clone();
        async move {
            upgrade.on_upgrade(move |mut ws| async move {
                let wire =
                    |reply: Reply| Message::Text(serde_json::to_string(&reply).unwrap().into());
                let Some(Ok(Message::Text(first))) = ws.recv().await else {
                    return;
                };
                let stream = match serde_json::from_str::<Request>(&first) {
                    Ok(Request::Follow { stream, .. })
                    | Ok(Request::FollowSpace { stream, .. })
                    | Ok(Request::FollowLinked { stream, .. }) => stream,
                    _ => return,
                };
                let watermark = |head| Reply::Watermark {
                    stream,
                    head,
                    checkpoint: None,
                    frames: None,
                    frame_counts: None,
                    compact: None,
                };
                if ws.send(wire(watermark(0))).await.is_err() {
                    return;
                }
                let mut seq = 0u64;
                let mut heartbeat = tokio::time::interval(Duration::from_secs(3));
                heartbeat.tick().await;
                loop {
                    tokio::select! {
                        _ = heartbeat.tick() => {
                            if ws.send(wire(watermark(seq))).await.is_err() {
                                break;
                            }
                        }
                        frame = ws.recv() => {
                            let Some(Ok(frame)) = frame else {
                                break;
                            };
                            let Message::Text(raw) = frame else {
                                continue;
                            };
                            match serde_json::from_str::<Request>(&raw) {
                                Ok(Request::Push(envelope)) => {
                                    if hold.load(Ordering::Acquire) {
                                        let (tx, rx) = oneshot::channel();
                                        if withheld.send((stream, tx)).is_err()
                                            || rx.await.is_err()
                                        {
                                            break;
                                        }
                                    }
                                    seq += 1;
                                    let receipt = Reply::Receipt {
                                        op: envelope.header.op,
                                        seq,
                                    };
                                    let entry = Reply::Entry(Entry { seq, envelope });
                                    if ws.send(wire(receipt)).await.is_err()
                                        || ws.send(wire(entry)).await.is_err()
                                    {
                                        break;
                                    }
                                }
                                Ok(Request::Ping) => {
                                    if ws.send(wire(watermark(seq))).await.is_err() {
                                        break;
                                    }
                                }
                                Ok(_) => {}
                                Err(_) => break,
                            }
                        }
                    }
                }
            })
        }
    });
    let server = service.spawn(async move {
        axum::serve(listener, Router::new().route("/v1/live", route))
            .await
            .unwrap()
    });

    let stream = Stream {
        server: Id::new_v4(),
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let profile = Profile {
        endpoint,
        binding: Binding {
            device: Id::new_v4(),
            stream,
        },
        key: Key::generate().encode(),
        token: Key::generate().encode(),
    };
    let root = Session::import_profile(
        dir.path().join("laptop").to_str().unwrap().into(),
        serde_json::to_vec(&profile).unwrap(),
    )
    .unwrap();
    wait_for("the ordinary Space to connect", || {
        let side = root.sidebar();
        side.paired && side.connected && side.status == "Live" && side.pending == 0
    });
    let isolated = root.create_isolated("Field".into()).unwrap();
    let protected = new_space(&root);
    wait_for("all three Spaces to be live", || {
        [&root, &isolated, &protected].iter().all(|s| {
            let side = s.sidebar();
            side.paired && side.connected && side.status == "Live" && side.pending == 0
        })
    });

    hold.store(true, Ordering::Release);
    for (label, space, url) in [
        ("ordinary", &root, "https://ordinary.test/pending"),
        ("isolated", &isolated, "https://isolated.test/pending"),
        ("protected", &protected, "https://protected.test/pending"),
    ] {
        let before = space.sidebar();
        assert!(
            before.paired && before.connected && !before.locked,
            "{label}"
        );
        assert_eq!(before.status, "Live", "{label}");
        assert_eq!(before.pending, 0, "{label}");

        let opened = space.open_url(String::new(), url.into()).unwrap();
        let (pushed_stream, release) = withheld.recv_timeout(Duration::from_secs(8)).unwrap();
        assert_eq!(pushed_stream, space.files.binding.stream, "{label}");

        let syncing = space.sidebar();
        assert!(
            syncing.paired && syncing.connected && !syncing.locked,
            "{label}"
        );
        assert_eq!(syncing.status, "Syncing", "{label}");
        assert_eq!(syncing.pending, 1, "{label}");
        assert_eq!(syncing.sequence, before.sequence, "{label}");
        assert!(
            syncing.rows.iter().any(|row| row.id == opened.id),
            "{label}"
        );

        release.send(()).unwrap();
        wait_for("relay confirmation", || {
            let side = space.sidebar();
            side.status == "Live" && side.pending == 0
        });

        let live = space.sidebar();
        assert!(live.paired && live.connected && !live.locked, "{label}");
        assert_eq!(live.status, "Live", "{label}");
        assert_eq!(live.pending, 0, "{label}");
        assert_eq!(live.sequence, before.sequence + 1, "{label}");
        assert!(live.rows.iter().any(|row| row.id == opened.id), "{label}");
    }

    drop((protected, isolated, root));
    server.abort();
}

#[test]
fn returning_phone_syncs_open_spaces_before_unlocking_the_protected_space() {
    let dir = tempdir().unwrap();
    let (_service, task, laptop, phone) = paired(dir.path());
    let laptop_isolated = laptop.create_isolated("Work".into()).unwrap();
    let isolated_id = laptop_isolated.isolated_id().unwrap();
    let laptop_protected = new_space(&laptop);
    wait_for("both Space entries on the phone", || {
        phone.isolated_spaces().len() == 1 && phone.protected_spaces().len() == 1
    });
    let protected_id = phone.protected_spaces()[0].id.clone();
    let phone_isolated = phone.open_isolated(isolated_id).unwrap();
    let phone_protected = unlock(&phone, &protected_id).unwrap();
    wait_for("all phone streams to be live", || {
        [&phone, &phone_isolated, &phone_protected]
            .iter()
            .all(|space| space.sidebar().connected && space.sidebar().pending == 0)
    });

    phone.set_online(false);
    wait_for("all phone streams to disconnect", || {
        [&phone, &phone_isolated, &phone_protected]
            .iter()
            .all(|space| !space.sidebar().connected)
    });
    phone.lock_protected_spaces().unwrap();
    assert!(phone_protected.sidebar().locked);
    assert!(!phone.sidebar().locked && !phone_isolated.sidebar().locked);

    for (space, url) in [
        (&laptop, "https://ordinary.test/return"),
        (&laptop_isolated, "https://isolated.test/return"),
        (&laptop_protected, "https://protected.test/return"),
    ] {
        space.open_url(String::new(), url.into()).unwrap();
    }
    wait_for("the laptop edits to reach the relay", || {
        [&laptop, &laptop_isolated, &laptop_protected]
            .iter()
            .all(|space| space.sidebar().connected && space.sidebar().pending == 0)
    });

    phone.set_online(true);
    phone.network_changed();
    phone.resume_sync();
    wait_for("both open phone streams to settle", || {
        let ordinary = phone.sidebar();
        let isolated = phone_isolated.sidebar();
        ordinary.connected
            && ordinary.pending == 0
            && ordinary
                .rows
                .iter()
                .any(|row| row.url == "https://ordinary.test/return")
            && isolated.connected
            && isolated.pending == 0
            && isolated
                .rows
                .iter()
                .any(|row| row.url == "https://isolated.test/return")
    });
    assert!(phone_protected.sidebar().locked);
    assert!(phone_protected.sidebar().rows.is_empty());
    assert!(!phone_protected.protected_active());
    drop(phone_protected);
    let restored = unlock(&phone, &protected_id).unwrap();
    wait_for("the protected phone stream to settle after unlock", || {
        let side = restored.sidebar();
        side.connected
            && side.pending == 0
            && side
                .rows
                .iter()
                .any(|row| row.url == "https://protected.test/return")
    });
    task.abort();
}
