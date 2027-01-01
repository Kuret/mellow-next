use super::*;
use crate::{
    protected::tests::{new_space, unlock},
    storage::tests::MemoryStore,
};
use tempfile::tempdir;

#[test]
fn password_edits_need_a_managed_profile_and_current_revisions() {
    let dir = tempdir().unwrap();
    let plain = Session::desktop(dir.path(), None).unwrap();
    assert!(plain.add_password_account(None).is_err());
    assert!(plain.set_password_suggestions(true).is_err());
    assert!(
        plain
            .set_password_access("", HOME, PasswordAccess::All)
            .is_err()
    );
    assert!(
        plain
            .set_password_save_excluded("", "https://site.test/", true)
            .is_err()
    );
    assert!(plain.password_settings("").is_err());
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let root = Session::managed(dir.path(), store.clone()).unwrap();
    let id = root.add_password_account(Some("Work".into())).unwrap();
    let first = root.password_settings("").unwrap();
    assert_eq!(first.access, PasswordAccess::All);
    assert_eq!(first.allowed, [id]);
    assert!(!first.accounts[0].confirmed && !first.suggest_saves);
    let revision = first.accounts[0].revision;
    let before = root.password_revision();
    root.confirm_password_account(id, revision).unwrap();
    assert_ne!(root.password_revision(), before);
    root.set_password_suggestions(true).unwrap();
    drop(root);
    let root = Session::managed(dir.path(), store).unwrap();
    let restored = root.password_settings("").unwrap();
    assert!(restored.accounts[0].confirmed && restored.suggest_saves);
    root.rename_password_account(id, revision, Some("Team".into()))
        .unwrap();
    assert!(!root.password_settings("").unwrap().accounts[0].confirmed);
    assert!(root.confirm_password_account(id, revision).is_err());
    assert!(root.remove_password_account(id, revision).is_err());
    let second = root.create_space("Other".into()).unwrap();
    root.set_password_access(&second, HOME, PasswordAccess::Off)
        .unwrap();
    assert!(
        root.set_password_access(&second, HOME, PasswordAccess::All)
            .is_err()
    );
    assert!(root.password_settings(&second).unwrap().allowed.is_empty());
    assert_eq!(root.password_settings("").unwrap().allowed, [id]);
    let before = root.password_settings("").unwrap();
    root.lock().unwrap();
    assert!(root.password_settings("").is_err());
    assert!(root.add_password_account(None).is_err());
    root.unlock().unwrap();
    assert!(root.password_settings("").unwrap() != before);
    let revision = root.password_settings("").unwrap().accounts[0].revision;
    root.remove_password_account(id, revision).unwrap();
    assert!(root.password_settings("").unwrap().accounts.is_empty());
}

#[test]
fn private_permissions_never_copy_selectors_or_site_exclusions_across_streams() {
    let dir = tempdir().unwrap();
    let root = Session::managed(dir.path(), Arc::new(MemoryStore::default())).unwrap();
    let id = root
        .add_password_account(Some("SyntheticSelector".into()))
        .unwrap();
    let revision = root.password_settings("").unwrap().accounts[0].revision;
    let other = root.add_password_account(None).unwrap();
    let directory = root.password_settings("").unwrap();
    assert!(!directory.allowed.contains(&other));
    let unnamed = directory.accounts.iter().find(|a| a.id == other).unwrap();
    assert!(
        root.confirm_password_account(other, unnamed.revision)
            .is_err()
    );
    let isolated = root.create_isolated("Separate".into()).unwrap();
    let protected = new_space(&root);
    let url = "https://child.private-site.test:8443/path-secret?canary";
    for child in [&protected, &isolated] {
        let partition = child.partition_id().unwrap();
        assert!(root.password_settings(&partition).is_err());
        assert_eq!(
            child.password_settings(&partition).unwrap().access,
            PasswordAccess::Off
        );
        assert!(child.password_settings("").unwrap().allowed.is_empty());
        assert!(child.add_password_account(None).is_err());
        assert!(child.remove_password_account(id, revision).is_err());
        child
            .set_password_access(&partition, HOME, PasswordAccess::Only([id].into()))
            .unwrap();
        child.confirm_password_account(id, revision).unwrap();
        child
            .set_password_save_excluded(&partition, url, true)
            .unwrap();
        let settings = child.password_settings("").unwrap();
        assert_eq!(settings.allowed, [id]);
        assert_eq!(settings.exclusions, ["private-site.test"]);
        assert!(settings.accounts.iter().any(|a| a.id == id && a.confirmed));
        let raw = serde_json::to_string(child.client.snapshot().model.as_ref().unwrap()).unwrap();
        assert!(raw.contains("private-site.test") && !raw.contains("SyntheticSelector"));
        assert!(!raw.contains("path-secret") && !raw.contains(&other.to_string()));
    }
    let raw = serde_json::to_string(root.client.snapshot().model.as_ref().unwrap()).unwrap();
    assert!(!raw.contains("private-site.test") && raw.contains("SyntheticSelector"));
    let partition = protected.partition_id().unwrap();
    root.lock_protected_spaces().unwrap();
    assert!(protected.password_settings("").is_err());
    assert!(
        protected
            .set_password_save_excluded("", url, false)
            .is_err()
    );
    drop(protected);
    let reopened = unlock(&root, &partition).unwrap();
    assert_eq!(reopened.password_settings("").unwrap().allowed, [id]);
    root.remove_password_account(id, revision).unwrap();
    let replacement = root
        .add_password_account(Some("Replacement".into()))
        .unwrap();
    for child in [&isolated, &reopened] {
        let settings = child.password_settings("").unwrap();
        assert!(settings.allowed.is_empty());
        assert_eq!(settings.access, PasswordAccess::Off);
        // The editor can immediately select another account without sending
        // a removed ID back to the stream or widening to All.
        child
            .set_password_access(
                "",
                settings.revision,
                PasswordAccess::Only([replacement].into()),
            )
            .unwrap();
        assert_eq!(child.password_settings("").unwrap().allowed, [replacement]);
    }
    drop(root);
    assert!(isolated.password_settings("").is_err());
    assert!(reopened.password_settings("").is_err());
}

#[test]
fn mobile_password_offers_never_override_a_space_or_disclose_selectors() {
    use PasswordReason::*;
    use PasswordState::*;
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let root = Arc::new(Session::managed(dir.path(), store.clone()).unwrap());
    let phone = MobilePasswords::new(root.clone());
    let expect = |state, reason| {
        assert_eq!(
            phone.policy(String::new()),
            PasswordPolicy { state, reason }
        )
    };
    expect(Eligible, Unconfigured);
    let initial = phone.revision(String::new());
    root.create_space("Other".into()).unwrap();
    assert_eq!(phone.revision(String::new()), initial);
    assert_eq!(phone.policy(Id::new_v4().to_string()).reason, Unavailable);
    let account = root
        .add_password_account(Some("SyntheticMobileSelector".into()))
        .unwrap();
    expect(Eligible, All);
    let configured = phone.revision(String::new());
    assert_ne!(configured, initial);
    let before = root.client.snapshot().model.clone().unwrap();
    phone.set_offers_enabled(false).unwrap();
    expect(Off, Device);
    phone.set_offers_enabled(true).unwrap();
    assert_eq!(root.client.snapshot().model.as_ref(), Some(&before));
    assert_ne!(phone.revision(String::new()), configured);
    root.set_password_access("", HOME, PasswordAccess::Only([account].into()))
        .unwrap();
    expect(Restricted, Subset);
    phone.set_offers_enabled(false).unwrap();
    phone.set_offers_enabled(true).unwrap();
    expect(Restricted, Subset);
    let rev = root.password_settings("").unwrap().revision;
    root.set_password_access("", rev, PasswordAccess::Off)
        .unwrap();
    expect(Off, Disabled);
    let child = root.create_isolated("Separate".into()).unwrap();
    let separate = MobilePasswords::new(child.clone());
    assert_eq!(separate.policy(String::new()).reason, Private);
    child
        .set_password_access("", HOME, PasswordAccess::All)
        .unwrap();
    assert_eq!(separate.policy(String::new()).state, Restricted);
    phone.set_offers_enabled(false).unwrap();
    assert!(!separate.offers_enabled());
    root.lock().unwrap();
    expect(Off, Locked);
    assert!(phone.set_offers_enabled(true).is_err());
    drop((phone, root, child, separate));
    let reopened = Arc::new(Session::managed(dir.path(), store).unwrap());
    assert!(!MobilePasswords::new(reopened).offers_enabled());
}

#[test]
fn hints_survive_restart_but_never_cross_accounts_spaces_or_grants() {
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let open = || Session::managed(dir.path(), store.clone()).unwrap();
    let root = open();
    let account = root
        .add_password_account(Some("SyntheticAccount".into()))
        .unwrap();
    let other = root.add_password_account(Some("Extra".into())).unwrap();
    let second = root.create_space("Extra".into()).unwrap();
    assert!(root.password_hint_key("", account).is_err());
    let mut revision = HOME;
    for field in root.password_settings("").unwrap().accounts {
        root.confirm_password_account(field.id, field.revision)
            .unwrap();
        if field.id == account {
            revision = field.revision;
        }
    }
    let key = root.password_hint_key("", account).unwrap();
    assert!(key != root.password_hint_key("", other).unwrap());
    assert!(key != root.password_hint_key(&second, account).unwrap());
    let payload = b"synthetic-opaque-hint-payload";
    let before = root.client.snapshot().pending;
    root.save_password_hints("", account, payload).unwrap();
    assert_eq!(before, root.client.snapshot().pending);
    assert!(root.password_hints("", other).unwrap().is_none());
    assert!(root.password_hints(&second, account).unwrap().is_none());
    root.lock().unwrap();
    assert!(root.password_hint_key("", account).is_err());
    assert!(root.password_hints("", account).is_err());
    assert!(root.clear_password_hints("", account).is_err());
    root.unlock().unwrap();
    assert!(key == root.password_hint_key("", account).unwrap());
    drop(root);
    crate::protected::tests::scan_for(
        dir.path(),
        &["SyntheticAccount", "synthetic-opaque-hint-payload"],
    );
    let root = open();
    assert!(key == root.password_hint_key("", account).unwrap());
    assert_eq!(root.password_hints("", account).unwrap().unwrap(), payload);
    root.clear_password_hints("", account).unwrap();
    assert!(root.password_hints("", account).unwrap().is_none());
    root.save_password_hints("", account, payload).unwrap();
    root.set_password_access("", HOME, PasswordAccess::Off)
        .unwrap();
    assert!(root.password_hint_key("", account).is_err());
    assert!(root.save_password_hints("", account, payload).is_err());
    assert!(root.password_hints("", account).is_err());
    let prior = root.password_settings("").unwrap().revision;
    root.set_password_access("", prior, PasswordAccess::All)
        .unwrap();
    assert!(key != root.password_hint_key("", account).unwrap());
    assert!(root.password_hints("", account).unwrap().is_none());
    let private = new_space(&root);
    assert!(private.password_hint_key("", account).is_err());
    private
        .set_password_access("", HOME, PasswordAccess::All)
        .unwrap();
    assert!(private.password_hint_key("", account).unwrap() != key);
    private.save_password_hints("", account, payload).unwrap();
    let path = private.hint_path("", account).unwrap();
    root.lock_protected_spaces().unwrap();
    assert!(private.password_hints("", account).is_err());
    assert!(path.exists());
    root.remove_password_account(account, revision).unwrap();
    assert!(!path.exists());
    assert!(root.password_hint_key("", account).is_err());
}

#[test]
fn hints_reject_stale_refreshes_corruption_and_oversize_payloads() {
    let dir = tempdir().unwrap();
    let root = Session::managed(dir.path(), Arc::new(MemoryStore::default())).unwrap();
    let id = root.add_password_account(Some("Synthetic".into())).unwrap();
    let rev = root.password_settings("").unwrap().accounts[0].revision;
    root.confirm_password_account(id, rev).unwrap();
    let current = root.password_settings("").unwrap();
    let other = root.create_space("Extra".into()).unwrap();
    assert!(
        root.save_password_hints_if_current(&other, id, b"wrong", &current)
            .is_err()
    );
    root.save_password_hints_if_current("", id, b"original", &current)
        .unwrap();
    root.set_password_suggestions(true).unwrap();
    assert!(
        root.save_password_hints_if_current("", id, b"stale", &current)
            .is_err()
    );
    assert_eq!(root.password_hints("", id).unwrap().unwrap(), b"original");
    let path = root.hint_path("", id).unwrap();
    let mut sealed = std::fs::read(&path).unwrap();
    sealed[0] ^= 1;
    std::fs::write(&path, sealed).unwrap();
    assert!(root.password_hints("", id).is_err());
    let current = root.password_settings("").unwrap();
    root.clear_password_hints("", id).unwrap();
    assert!(
        root.save_password_hints_if_current("", id, b"late", &current)
            .is_err()
    );
    assert!(!path.exists());
    let mut large = vec![3; 8 * 1024 * 1024];
    root.save_password_hints("", id, &large).unwrap();
    large.push(0);
    assert!(root.save_password_hints("", id, &large).is_err());
    assert_eq!(
        root.password_hints("", id).unwrap().unwrap().len(),
        large.len() - 1
    );
}

#[test]
fn peer_rename_and_policy_changes_revoke_local_bindings_and_retire_files() {
    use crate::peers::{paired, wait_for};
    let dir = tempdir().unwrap();
    let (runtime, task, a, b) = paired(dir.path());
    drop((a, b));
    let managed = |name| {
        Arc::new(
            Session::managed(&dir.path().join(name), Arc::new(MemoryStore::default())).unwrap(),
        )
    };
    let owner = managed("laptop");
    let peer = managed("phone");
    let mobile = MobilePasswords::new(peer.clone());
    let before = mobile.revision(String::new());
    let id = owner
        .add_password_account(Some("SyntheticPeerSelector".into()))
        .unwrap();
    let revision = owner.password_settings("").unwrap().accounts[0].revision;
    owner.confirm_password_account(id, revision).unwrap();
    owner.set_password_suggestions(true).unwrap();
    wait_for("the account", || {
        peer.password_settings("").is_ok_and(|s| s.allowed == [id])
    });
    let local = peer.password_settings("").unwrap();
    assert!(!local.accounts[0].confirmed && !local.suggest_saves);
    assert_ne!(before, mobile.revision(String::new()));
    peer.confirm_password_account(id, revision).unwrap();
    assert!(peer.password_hint_key("", id).unwrap() != owner.password_hint_key("", id).unwrap());
    peer.save_password_hints("", id, b"synthetic-peer-bytes")
        .unwrap();
    let path = peer.hint_path("", id).unwrap();
    assert!(path.exists() && owner.password_hints("", id).unwrap().is_none());
    let before = mobile.revision(String::new());
    owner
        .rename_password_account(id, revision, Some("Replacement".into()))
        .unwrap();
    wait_for("retiring the old binding", || {
        !path.exists()
            && peer
                .password_settings("")
                .is_ok_and(|s| !s.accounts[0].confirmed)
    });
    assert_ne!(before, mobile.revision(String::new()));
    assert!(peer.password_hint_key("", id).is_err());
    let revision = peer.password_settings("").unwrap().accounts[0].revision;
    peer.confirm_password_account(id, revision).unwrap();
    peer.save_password_hints("", id, b"synthetic-peer-bytes")
        .unwrap();
    let path = peer.hint_path("", id).unwrap();
    owner
        .set_password_access("", HOME, PasswordAccess::Off)
        .unwrap();
    wait_for("remote Off", || {
        !path.exists() && mobile.policy(String::new()).reason == PasswordReason::Disabled
    });
    assert!(peer.password_hint_key("", id).is_err());
    // Windows locks parts of the SQLite shared-memory files while either
    // peer or the relay is live. Close all three before scanning every file.
    drop((mobile, owner, peer));
    task.abort();
    drop(runtime);
    crate::protected::tests::scan_for(
        dir.path(),
        &["SyntheticPeerSelector", "synthetic-peer-bytes"],
    );
}

#[test]
fn password_policy_reads_do_not_wait_for_the_sqlite_writer() {
    use std::{sync::mpsc::channel, time::Duration};
    let dir = tempdir().unwrap();
    let root = Arc::new(Session::managed(dir.path(), Arc::new(MemoryStore::default())).unwrap());
    let client = root.client.clone();
    let (writer, started) = channel();
    let (done, ready) = channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            client
                .update_local(LOCAL, |_: &mut Local| {
                    writer.send(()).unwrap();
                    ready.recv_timeout(Duration::from_secs(3)).unwrap();
                })
                .unwrap();
        });
        started.recv().unwrap();
        let phone = MobilePasswords::new(root.clone());
        let _ = phone.revision(String::new());
        assert_eq!(phone.policy(String::new()).state, PasswordState::Eligible);
        assert!(phone.offers_enabled());
        let _ = root.password_revision();
        assert!(root.password_settings("").unwrap().accounts.is_empty());
        done.send(()).unwrap();
    });
}

/// A managed profile with one usable account.
fn with_account(dir: &std::path::Path, store: &Arc<MemoryStore>) -> (Session, Id) {
    let root = Session::managed(dir, store.clone()).unwrap();
    let id = root.add_password_account(Some("Synthetic".into())).unwrap();
    let rev = root.password_settings("").unwrap().accounts[0].revision;
    root.confirm_password_account(id, rev).unwrap();
    (root, id)
}

fn cache(root: &Session) -> PasswordCache {
    root.password_settings("").unwrap().cache
}

fn saved(root: &Session) -> usize {
    std::fs::read_dir(&root.password_device.as_ref().unwrap().hints).map_or(0, Iterator::count)
}

#[test]
fn switching_the_cache_retires_every_index_and_outstanding_write() {
    use PasswordCache::*;
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (root, id) = with_account(dir.path(), &store);
    assert_eq!(cache(&root), Websites);
    let second = root.create_space("Extra".into()).unwrap();
    let private = new_space(&root);
    private
        .set_password_access("", HOME, PasswordAccess::All)
        .unwrap();
    let partition = private.partition_id().unwrap();
    private.save_password_hints("", id, b"private").unwrap();
    root.save_password_hints("", id, b"tags").unwrap();
    root.save_password_hints(&second, id, b"tags").unwrap();
    let original = root.hint_path("", id).unwrap();
    let bytes = std::fs::read(&original).unwrap();
    let key = root.password_hint_key("", id).unwrap();
    let before = root.password_settings("").unwrap();
    let pending = root.client.snapshot().pending;
    let model = root.client.snapshot().model.clone();

    // Choosing the current mode keeps the indexes and pending approvals.
    root.set_password_cache(Websites).unwrap();
    assert!(root.password_settings("").unwrap() == before && saved(&root) == 3);

    root.lock_protected_spaces().unwrap();
    drop(private);
    let token = root.password_revision();
    root.set_password_cache(Usernames).unwrap();
    assert_eq!((cache(&root), saved(&root)), (Usernames, 0));
    assert_ne!(root.password_revision(), token);
    assert!(root.password_hint_key("", id).unwrap() != key);
    assert!(
        root.save_password_hints_if_current("", id, b"late", &before)
            .is_err()
    );
    // Nothing goes to the shared stream.
    assert_eq!(root.client.snapshot().pending, pending);
    assert_eq!(root.client.snapshot().model, model);
    let private = unlock(&root, &partition).unwrap();
    assert_eq!(cache(&private), Usernames);
    assert!(private.password_hints("", id).unwrap().is_none());
    private.save_password_hints("", id, b"names").unwrap();
    root.save_password_hints("", id, b"names").unwrap();
    let named = root.hint_path("", id).unwrap();
    let names = std::fs::read(&named).unwrap();

    // A Space can switch the device too. Returning to an earlier mode does
    // not bring back its name, its key or a file restored from a backup.
    private.set_password_cache(Websites).unwrap();
    assert_eq!((cache(&root), saved(&root)), (Websites, 0));
    let current = root.hint_path("", id).unwrap();
    assert!(current != original && current != named);
    assert!(root.password_hint_key("", id).unwrap() != key);
    for (path, old) in [(&original, &bytes), (&named, &names)] {
        std::fs::write(path, old).unwrap();
        assert!(root.password_hints("", id).unwrap().is_none());
        std::fs::write(&current, old).unwrap();
        assert!(root.password_hints("", id).is_err());
        std::fs::remove_file(&current).unwrap();
    }
    root.save_password_hints("", id, b"new").unwrap();
    drop((private, root));
    let root = Session::managed(dir.path(), store).unwrap();
    assert!(!original.exists() && !named.exists());
    assert_eq!(root.password_hints("", id).unwrap().unwrap(), b"new");
}

#[test]
fn a_cache_that_is_off_stores_nothing_and_survives_an_earlier_build() {
    use PasswordCache::*;
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (root, id) = with_account(dir.path(), &store);
    root.save_password_hints("", id, b"tags").unwrap();
    let legacy = root.hint_path("", id).unwrap();
    let bytes = std::fs::read(&legacy).unwrap();
    root.set_password_cache(Off).unwrap();
    let off = |root: &Session| {
        assert_eq!((cache(root), saved(root)), (Off, 0));
        assert!(root.password_hint_key("", id).is_err());
        assert!(root.save_password_hints("", id, b"tags").is_err());
        assert!(root.password_hints("", id).unwrap().is_none());
        assert!(root.password_hints("", Id::new_v4()).is_err());
        root.clear_password_hints("", id).unwrap();
        assert_eq!(saved(root), 0);
    };
    off(&root);
    root.lock().unwrap();
    assert!(root.set_password_cache(Usernames).is_err());
    // An earlier build rewrites the shared local record and saves its own
    // index, or stops before it can rename a temporary file.
    std::fs::write(&legacy, &bytes).unwrap();
    std::fs::write(legacy.with_file_name(".tmpSynthetic"), &bytes).unwrap();
    root.unlock().unwrap();
    off(&root);
    root.update_password_local(|local| local.suggest_saves = true)
        .unwrap();
    std::fs::write(&legacy, &bytes).unwrap();
    drop(root);
    let root = Session::managed(dir.path(), store.clone()).unwrap();
    off(&root);
    // A choice that this build can't read never turns the cache on.
    root.client.replace_local(cache::SLOT, &"Later").unwrap();
    drop(root);
    let root = Session::managed(dir.path(), store).unwrap();
    off(&root);
    root.set_password_cache(Usernames).unwrap();
    root.save_password_hints("", id, b"names").unwrap();
    // The prune of an earlier build knows only the plain revisions.
    let scope = Id::new_v5(&root.files.binding.stream.scope, b"password-hints");
    let revision = root.password_settings("").unwrap().accounts[0].revision;
    let plain = Id::new_v5(&scope, revision.as_bytes()).to_string();
    let path = root.hint_path("", id).unwrap();
    assert!(!path.to_str().unwrap().contains(&plain));
    assert!(legacy.to_str().unwrap().contains(&plain));
}

#[test]
fn a_failed_cleanup_is_reported_and_can_be_retried() {
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (root, id) = with_account(dir.path(), &store);
    root.save_password_hints("", id, b"tags").unwrap();
    let path = root.hint_path("", id).unwrap();
    let hints = path.parent().unwrap();
    let blocked = hints.join("synthetic-directory");
    std::fs::create_dir(&blocked).unwrap();
    assert!(root.set_password_cache(PasswordCache::Usernames).is_err());
    assert_eq!(cache(&root), PasswordCache::Usernames);
    assert!(!path.exists() && root.password_hints("", id).unwrap().is_none());
    assert!(root.set_password_cache(PasswordCache::Usernames).is_err());
    std::fs::remove_dir(&blocked).unwrap();
    root.set_password_cache(PasswordCache::Usernames).unwrap();
    assert_eq!(saved(&root), 0);

    let plain = tempdir().unwrap();
    let plain = Session::desktop(plain.path(), None).unwrap();
    assert!(plain.set_password_cache(PasswordCache::Off).is_err());
}

#[test]
fn a_save_that_races_a_switch_never_lands() {
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let (root, id) = with_account(dir.path(), &store);
    let large = vec![7; 1024 * 1024];
    for _ in 0..8 {
        root.set_password_cache(PasswordCache::Usernames).unwrap();
        let before = root.password_settings("").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    let _ = root.save_password_hints_if_current("", id, &large, &before);
                });
            }
            root.set_password_cache(PasswordCache::Off).unwrap();
        });
        assert_eq!(saved(&root), 0);
    }
}
