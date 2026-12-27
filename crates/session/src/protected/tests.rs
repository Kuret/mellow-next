use super::Access;
use crate::{Action, DropTarget, Key, LabError, Session, read_profile};
use mellow_relay::Log;
use mellow_sync::{Binding, Profile, Replica};
use std::{
    fs,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tempfile::tempdir;
use tokio::{net::TcpListener, runtime::Builder};

const PASSWORD: &str = "private synthetic river test phrase";
const NAME: &str = "Orchard hidden window";
const LINK: &str = "https://private-window.test/unsaved";

pub(super) fn wait_for(what: &str, check: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(12);
    while !check() {
        assert!(Instant::now() < end, "Timed out waiting for {what}");
        thread::sleep(Duration::from_millis(8));
    }
}

pub(super) fn scan(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            scan(&path);
        } else {
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                // The last SQLite connection may unlink its transient files
                // between read_dir and read as the sync task shuts down.
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && ["-wal", "-shm", "-journal"]
                            .iter()
                            .any(|s| entry.file_name().to_string_lossy().ends_with(s)) =>
                {
                    continue;
                }
                Err(e) => panic!("Cannot inspect {}: {e}", path.display()),
            };
            for text in [PASSWORD, NAME, LINK, "private-window.test"] {
                assert!(!bytes.windows(text.len()).any(|p| p == text.as_bytes()));
            }
        }
    }
}

pub(super) fn new_space(root: &Session) -> Arc<Session> {
    root.create_protected(root.begin_protected().unwrap(), PASSWORD.into())
        .unwrap()
}

fn unlock(root: &Session, id: &str) -> Result<Arc<Session>, LabError> {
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
    let first = local.begin_protected().unwrap();
    let child = local
        .create_protected(first.clone(), PASSWORD.into())
        .unwrap();
    assert!(matches!(
        local.create_protected(first, PASSWORD.into()),
        Err(LabError::Locked)
    ));
    let id = local.protected_spaces().remove(0).id;
    assert!(!local.is_protected() && child.is_protected() && child.protected_active());
    assert!(!child.has_trial() && child.protected_spaces().is_empty());
    assert!(child.begin_protected().is_err() && child.create_space("Nested".into()).is_err());
    assert!(child.review_zen(vec![]).is_err() && child.page(false).is_err());
    child.rename_space(String::new(), NAME.into()).unwrap();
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

pub(super) fn paired(
    dir: &Path,
) -> (
    tokio::runtime::Runtime,
    tokio::task::JoinHandle<()>,
    Arc<Session>,
    Arc<Session>,
) {
    let mut relay = Log::create(&dir.join("relay.sqlite")).unwrap();
    let stream = relay.add_stream().unwrap();
    let key = Key::generate();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let mut enroll = |name: &str| {
        let (device, token) = relay.enroll(stream).unwrap();
        let credential = Profile {
            endpoint: endpoint.clone(),
            token,
            binding: Binding { device, stream },
            key: key.encode(),
        };
        Session::import_profile(
            dir.join(name).to_str().unwrap().into(),
            serde_json::to_vec(&credential).unwrap(),
        )
        .unwrap()
    };
    let a = enroll("laptop");
    let b = enroll("phone");
    let task = service.spawn(async move {
        axum::serve(listener, mellow_relay::router(relay))
            .await
            .unwrap()
    });
    wait_for("the two peers", || {
        a.sidebar().connected && b.sidebar().connected
    });
    (service, task, a, b)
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
