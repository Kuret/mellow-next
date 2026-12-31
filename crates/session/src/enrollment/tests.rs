#[cfg(target_os = "linux")]
mod change;
mod local_copy;
mod waiting;
use super::*;
use crate::{DeviceStorage, peers::wait_for, storage::tests::MemoryStore};
use mellow_relay::Log;
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::tempdir;
use tokio::{
    net::TcpListener,
    runtime::{Builder, Runtime},
};

fn server(dir: &Path) -> (Runtime, Zeroizing<String>) {
    let path = dir.join("relay.sqlite");
    let mut relay = Log::create(&path).unwrap();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let setup = relay.first_device(&endpoint, false).unwrap();
    service.spawn(async move {
        axum::serve(listener, mellow_relay::router(relay))
            .await
            .unwrap()
    });
    (service, setup.encode())
}

fn choose(core: &Session, cmd: LinkCommand, value: &str) -> Result<Option<Arc<Session>>> {
    core.change_link(core.device_link()?.id, cmd, value.into())
}

fn step(core: &Session, expected: LinkStep) -> DeviceLink {
    let page = core.device_link().unwrap();
    assert_eq!(page.step, expected);
    match expected {
        LinkStep::First | LinkStep::Review => {
            assert!(page.detail.contains("visits in ordinary Spaces"));
        }
        LinkStep::BeforeBackup | LinkStep::Restore | LinkStep::Approve => {
            assert!(page.detail.contains("visits"));
        }
        _ => {}
    }
    page
}

fn start(core: &Session, code: &str) -> Arc<Session> {
    step(core, LinkStep::Enter);
    choose(core, LinkCommand::Review, code).unwrap();
    step(core, LinkStep::First);
    choose(core, LinkCommand::Next, "").unwrap().unwrap()
}

fn no_secrets(dir: &Path, keys: &[&str]) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            no_secrets(&path, keys);
            continue;
        }
        let data = crate::tests::profile_bytes(&path).unwrap();
        for key in keys {
            assert!(!data.windows(key.len()).any(|s| s == key.as_bytes()));
        }
    }
}

#[test]
fn encrypted_pairing_survives_restarts_and_transfers_only_shared_tabs() {
    use LinkCommand::*;
    let root = tempdir().unwrap();
    let (service, setup) = server(root.path());
    let a = root.path().join("desktop");
    let b = root.path().join("fold");
    let first = Arc::new(MemoryStore::default());
    let second = Arc::new(MemoryStore::default());
    let open_a = || Session::managed(&a, first.clone()).unwrap();
    let open_b = || Session::managed(&b, second.clone()).unwrap();
    let local = open_a();
    local
        .open_url("".into(), "https://local.test/".into())
        .unwrap();
    let owner = start(&local, &setup);
    assert!(!local.has_pending_link().unwrap());
    step(&owner, LinkStep::Linked);
    assert!(owner.sidebar().paired && owner.sidebar().rows.is_empty());
    let shared = owner
        .open_url("".into(), "https://lake.test/".into())
        .unwrap();
    choose(&owner, Invite, "").unwrap();
    let share = step(&owner, LinkStep::Share);
    let code = Zeroizing::new(owner.device_link_text(share.id.clone()).unwrap());
    assert!(
        owner
            .device_link_qr(share.id.clone())
            .unwrap()
            .starts_with(b"\x89PNG")
    );

    let phone = open_b();
    choose(&phone, Review, &code).unwrap();
    let preview = step(&phone, LinkStep::Review);
    assert_eq!(share.endpoint, preview.endpoint);
    assert!(!phone.sidebar().paired);
    choose(&owner, Next, "").unwrap();
    step(&owner, LinkStep::Share);
    assert!(matches!(
        phone.pair_profile(Vec::new()),
        Err(LabError::LinkBusy)
    ));
    choose(&phone, Next, "").unwrap();
    let phone_step = step(&phone, LinkStep::Verify);
    let digits = Zeroizing::new(phone.device_link_text(phone_step.id.clone()).unwrap());
    assert_eq!(digits.len(), 8);
    drop(phone);
    drop(owner);
    let owner = open_a();
    choose(&owner, Next, "").unwrap();
    step(&owner, LinkStep::Approve);
    assert!(owner.device_link_qr(share.id.clone()).is_err());
    assert!(owner.device_link_text(share.id).is_err());
    let wrong = if digits.as_str() == "00000000" {
        "87654321"
    } else {
        "00000000"
    };
    assert!(matches!(
        choose(&owner, Approve, wrong),
        Err(LabError::LinkMismatch)
    ));
    owner.lock().unwrap();
    assert!(matches!(owner.device_link(), Err(LabError::Locked)));
    owner.unlock().unwrap();
    owner.set_online(false);
    assert!(matches!(
        choose(&owner, Approve, &digits),
        Err(LabError::LinkOffline)
    ));
    owner.set_online(true);
    let phone = open_b();
    assert!(phone.device_link_text(phone_step.id).unwrap() == *digits);
    choose(&phone, Next, "").unwrap();
    step(&phone, LinkStep::Verify);
    choose(&owner, Approve, &digits).unwrap();
    step(&owner, LinkStep::Sent);
    let peer = choose(&phone, Next, "").unwrap().unwrap();
    assert!(!phone.has_pending_link().unwrap());
    choose(&owner, Next, "").unwrap();
    step(&owner, LinkStep::Linked);
    step(&peer, LinkStep::Linked);
    wait_for("the approved device", || {
        peer.sidebar().connected && peer.current_visit(shared.id.clone()).is_some()
    });
    assert_eq!(peer.sidebar().rows.len(), 1);
    let more = peer
        .open_url("".into(), "https://ridge.test/".into())
        .unwrap();
    wait_for("a return edit", || {
        owner.current_visit(more.id.clone()).is_some()
    });
    let primary = owner.device_profile().unwrap();
    let other = peer.device_profile().unwrap();
    assert!(primary.key == other.key && primary.token != other.token);
    let client = primary.binding.device;
    let db = Log::open(&root.path().join("relay.sqlite")).unwrap();
    db.revoke(client).unwrap();
    assert!(matches!(
        choose(&owner, Invite, ""),
        Err(LabError::LinkClosed)
    ));
    choose(&owner, Cancel, "").unwrap();
    drop(db);
    drop(owner);
    drop(phone);
    drop(peer);
    drop(local);
    step(&open_b(), LinkStep::Linked);
    drop(service);
    no_secrets(
        root.path(),
        &[
            &primary.key,
            &primary.token,
            &other.token,
            &setup,
            &code,
            "https://lake.test/",
            "https://local.test/",
        ],
    );
}

#[derive(Default)]
struct Store {
    memory: MemoryStore,
    fail: AtomicBool,
}
impl DeviceStorage for Store {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>> {
        if self.fail.load(Ordering::SeqCst) {
            return None;
        }
        self.memory.protect(slot, key)
    }
    fn recover(&self, slot: String, wrapped: Vec<u8>) -> Option<Vec<u8>> {
        self.memory.recover(slot, wrapped)
    }
}

#[test]
fn failed_wrapping_resumes_without_registering_a_second_owner() {
    let root = tempdir().unwrap();
    let (_service, code) = server(root.path());
    let dir = root.path().join("first");
    let storage = Arc::new(Store::default());
    let open = || Session::managed(&dir, storage.clone()).unwrap();
    let original = open();
    choose(&original, LinkCommand::Review, &code).unwrap();
    storage.fail.store(true, Ordering::SeqCst);
    assert!(matches!(
        choose(&original, LinkCommand::Next, ""),
        Err(LabError::Save)
    ));
    assert!(!dir.join(PAIRED).exists());
    let Role::New(joining) = original.enrollment().unwrap().unwrap().role else {
        panic!()
    };
    let confirmed = joining.finish().unwrap();
    drop(original);
    storage.fail.store(false, Ordering::SeqCst);
    let restored = open();
    step(&restored, LinkStep::Install);
    let connected = choose(&restored, LinkCommand::Next, "").unwrap().unwrap();
    step(&connected, LinkStep::Linked);
    let profile = connected.device_profile().unwrap();
    assert_eq!(profile.binding, confirmed.binding);
    assert!(confirmed.key == profile.key && confirmed.token == profile.token);
    let db = Log::open(&root.path().join("relay.sqlite")).unwrap();
    assert_eq!(
        db.authenticate(&mellow_relay::credential_digest(&profile.token))
            .unwrap(),
        Some(profile.binding.device)
    );
}

#[test]
fn stale_actions_cannot_retarget_a_code_or_replace_a_paired_profile() {
    let dir = tempdir().unwrap();
    let (_service, code) = server(dir.path());
    let local =
        Session::managed(&dir.path().join("local"), Arc::new(MemoryStore::default())).unwrap();
    assert!(matches!(
        choose(&local, LinkCommand::Review, "not a device code"),
        Err(LabError::LinkInvalid)
    ));
    choose(&local, LinkCommand::Review, &code).unwrap();
    let old = step(&local, LinkStep::First).id;
    choose(&local, LinkCommand::Cancel, "").unwrap();
    choose(&local, LinkCommand::Review, &code).unwrap();
    assert!(matches!(
        local.change_link(old, LinkCommand::Next, String::new()),
        Err(LabError::LinkChanged)
    ));
    let paired = choose(&local, LinkCommand::Next, "").unwrap().unwrap();
    step(&local, LinkStep::Unavailable);
    assert!(matches!(
        choose(&paired, LinkCommand::Review, &code),
        Err(LabError::LinkChanged)
    ));
    let test = Session::desktop(&dir.path().join("test"), None).unwrap();
    step(&test, LinkStep::Unavailable);
    assert!(matches!(
        choose(&test, LinkCommand::Review, &code),
        Err(LabError::LinkChanged)
    ));
}
#[test]
fn returning_to_local_keeps_profiles_separate_across_restart() {
    let root = tempdir().unwrap();
    let (_service, setup) = server(root.path());
    let dir = root.path().join("browser");
    let keys = Arc::new(MemoryStore::default());
    let open = || Session::managed(&dir, keys.clone());
    let local = open().unwrap();
    assert!(!local.can_switch_profile());
    assert!(local.switch_profile().is_err());
    let a = local
        .open_url("".into(), "https://private.test/".into())
        .unwrap();
    let local_sites = local.mobile_site_id().unwrap();
    let linked = start(&local, &setup);
    let b = linked
        .open_url("".into(), "https://shared.test/".into())
        .unwrap();
    let other_sites = linked.mobile_site_id().unwrap();
    assert_ne!(other_sites, local_sites);
    assert!(linked.can_switch_profile());
    assert!(linked.can_copy_local_tabs());
    assert!(!local.can_copy_local_tabs());
    assert!(linked.read_offline_tabs().is_err());
    // An active window already owns the target writer. The choice cannot change.
    assert!(linked.switch_profile().is_err());
    assert!(!dir.join("active-profile").exists());
    drop(local);
    {
        let review = linked.read_offline_tabs().unwrap();
        assert_ne!(review.scope, linked.files.binding.stream.scope);
        assert!(review.model.nodes.contains_key(&a.id.parse().unwrap()));
        assert!(!review.model.nodes.contains_key(&b.id.parse().unwrap()));
        assert!(linked.switch_profile().is_err());
    }
    linked.lock().unwrap();
    assert!(!linked.can_copy_local_tabs());
    assert!(linked.read_offline_tabs().is_err());
    assert!(!linked.can_switch_profile());
    assert!(linked.switch_profile().is_err());
    linked.unlock().unwrap();
    let (rename, _) = linked.rename_field(false, &b.id).unwrap();
    let tab = linked
        .prepare_ordinary_new_tab(String::new(), "https://queued.test/".into())
        .unwrap();
    let before = linked.switch_profile().unwrap();
    assert!(rename.save("Queued".into()).is_err());
    assert!(tab.save().is_err());
    assert_eq!(before.mobile_site_id().unwrap(), local_sites);
    assert!(!before.has_trial());
    assert!(!before.sidebar().paired);
    step(&before, LinkStep::Unavailable);
    assert!(before.can_switch_profile());
    assert_eq!(before.sidebar().rows[0].id, a.id);
    drop(before);
    drop(linked);
    let current = open().unwrap();
    assert_eq!(current.sidebar().rows.len(), 1);
    assert_eq!(current.sidebar().rows[0].id, a.id);
    let next = current.switch_profile().unwrap();
    assert!(next.sidebar().paired);
    assert_eq!(next.mobile_site_id().unwrap(), other_sites);
    assert_eq!(next.sidebar().rows[0].id, b.id);
    drop(next);
    drop(current);
    let last = open().unwrap();
    assert!(last.sidebar().paired);
    assert_eq!(last.sidebar().rows.len(), 1);
    step(&last, LinkStep::Linked);
    drop(last);
    let selected = dir.join("active-profile");
    fs::write(&selected, b"unknown").unwrap();
    assert!(open().is_err());
    fs::write(&selected, b"linked").unwrap();
    fs::rename(dir.join(PAIRED), dir.join("backup")).unwrap();
    assert!(open().is_err());
}
fn pair_to(owner: &Session, local: &Session) -> Arc<Session> {
    use LinkCommand::*;
    choose(owner, Invite, "").unwrap();
    let code = owner
        .device_link_text(step(owner, LinkStep::Share).id)
        .unwrap();
    choose(local, Review, &code).unwrap();
    choose(local, Next, "").unwrap();
    let pass = local
        .device_link_text(step(local, LinkStep::Verify).id)
        .unwrap();
    choose(owner, Next, "").unwrap();
    choose(owner, Approve, &pass).unwrap();
    let peer = choose(local, Next, "").unwrap().unwrap();
    choose(owner, Next, "").unwrap();
    wait_for("the new device", || peer.sidebar().connected);
    peer
}

#[test]
fn removal_is_bound_to_the_reviewed_device_and_fresh_keys_survive_reopening() {
    let dir = tempdir().unwrap();
    let (_service, setup) = server(dir.path());
    let vault = Arc::new(MemoryStore::default());
    let open = |name: &str| Session::managed(&dir.path().join(name), vault.clone()).unwrap();
    let initial = open("a");
    assert!(matches!(
        initial.linked_devices(),
        Err(LabError::DeviceAccess)
    ));
    let owner = start(&initial, &setup);
    let first = pair_to(&owner, &open("b"));
    let second = pair_to(&first, &open("c"));
    let rows = owner.linked_devices().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].current);
    assert_eq!(rows[0].id, owner.files.binding.device.to_string());
    assert!(matches!(
        owner.remove_linked_device(rows[0].clone()),
        Err(LabError::DeviceChanged)
    ));
    let choice = |session: &Session| {
        rows.iter()
            .find(|r| r.id == session.files.binding.device.to_string())
            .unwrap()
            .clone()
    };
    owner.lock().unwrap();
    assert!(matches!(
        owner.remove_linked_device(choice(&first)),
        Err(LabError::Locked)
    ));
    owner.unlock().unwrap();
    let protected = owner.create_isolated("Local test".into()).unwrap();
    assert!(matches!(protected.linked_devices(), Err(LabError::Locked)));
    owner.remove_linked_device(choice(&first)).unwrap();
    assert!(matches!(
        owner.remove_linked_device(choice(&second)),
        Err(LabError::DeviceChanged)
    ));
    wait_for("retired credential", || {
        first.sidebar().status == "Access revoked"
    });
    let page = owner
        .open_url("".into(), "https://survivor.test/".into())
        .unwrap();
    wait_for("updates after removal", || {
        second.current_visit(page.id.clone()).is_some()
    });
    assert!(first.current_visit(page.id.clone()).is_none());
    drop(protected);
    drop(owner);
    let reopened = open("a");
    let fresh = pair_to(&reopened, &open("d"));
    wait_for("replay on the next device", || {
        fresh.current_visit(page.id.clone()).is_some()
    });
    assert_eq!(fresh.linked_devices().unwrap().len(), 3);
    let old_id = first.files.binding.device;
    assert!(
        !reopened
            .linked_devices()
            .unwrap()
            .iter()
            .any(|d| d.id == old_id.to_string())
    );
    no_secrets(dir.path(), &["https://survivor.test/", &setup]);
}
#[test]
fn one_time_recovery_survives_failed_storage_without_unlocking_a_protected_space() {
    use LinkCommand::*;
    let root = tempdir().unwrap();
    let (_service, setup) = server(root.path());
    let first = Arc::new(Store::default());
    let managed = || Session::managed(&root.path().join("first"), first.clone()).unwrap();
    let owner = start(&managed(), &setup);
    wait_for("the first installation", || owner.sidebar().connected);
    choose(&owner, Backup, "").unwrap();
    step(&owner, LinkStep::BeforeBackup);
    choose(&owner, Cancel, "").unwrap();
    assert_eq!(owner.linked_devices().unwrap().len(), 1);
    choose(&owner, Backup, "").unwrap();
    let request = step(&owner, LinkStep::BeforeBackup);
    choose(&owner, Next, "").unwrap();
    assert!(matches!(
        owner.change_link(request.id, Next, String::new()),
        Err(LabError::LinkChanged)
    ));
    let saved = step(&owner, LinkStep::BackupCode).id;
    let code = Zeroizing::new(owner.device_link_text(saved.clone()).unwrap());
    assert!(
        owner
            .device_link_qr(saved.clone())
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    assert!(code.starts_with("mellow-recovery-v1:"));
    drop(owner);
    let owner = managed();
    assert!(owner.device_link_text(saved.clone()).unwrap() == *code);
    choose(&owner, Next, "").unwrap();
    step(&owner, LinkStep::Linked);
    assert!(owner.device_link_text(saved).is_err());
    let list = owner.linked_devices().unwrap();
    assert!(list.len() == 2 && list[1].recovery && !list[1].current);
    choose(&owner, Backup, "").unwrap();
    assert!(matches!(
        choose(&owner, Next, ""),
        Err(LabError::RecoveryExists)
    ));
    choose(&owner, Cancel, "").unwrap();
    let ordinary = owner
        .open_url("".into(), "https://ordinary.test/".into())
        .unwrap();
    let isolated = owner.create_isolated("Journal".into()).unwrap();
    let work = isolated
        .open_url("".into(), "https://separate.test/".into())
        .unwrap();
    let password = "only the protected Space uses this sample";
    let safe = owner
        .create_protected(owner.begin_protected().unwrap(), password.into())
        .unwrap();
    let private = safe
        .open_url("".into(), "https://protected.test/".into())
        .unwrap();
    wait_for("three saved histories", || {
        [&owner, &isolated, &safe]
            .iter()
            .all(|s| s.sidebar().pending == 0 && s.sidebar().connected)
    });
    drop((owner, safe, isolated));
    let vault = Arc::new(Store::default());
    let open = || Session::managed(&root.path().join("replacement"), vault.clone()).unwrap();
    let replacement = open();
    choose(&replacement, Review, &code).unwrap();
    step(&replacement, LinkStep::Restore);
    vault.fail.store(true, Ordering::SeqCst);
    assert!(matches!(
        choose(&replacement, Next, ""),
        Err(LabError::Save)
    ));
    drop(replacement);
    vault.fail.store(false, Ordering::SeqCst);
    let replacement = open();
    step(&replacement, LinkStep::Install);
    let recovered = choose(&replacement, Next, "").unwrap().unwrap();
    wait_for("the restored directory", || {
        recovered.current_visit(ordinary.id.clone()).is_some()
            && recovered.protected_spaces().len() == 1
            && recovered.isolated_spaces().len() == 1
    });
    let separate = recovered
        .open_isolated(recovered.isolated_spaces()[0].id.clone())
        .unwrap();
    wait_for("the isolated tab", || {
        separate.current_visit(work.id.clone()).is_some()
    });
    let sid = recovered.protected_spaces()[0].id.clone();
    assert!(recovered.current_visit(private.id.clone()).is_none());
    assert!(matches!(
        recovered.open_protected(
            recovered.begin_protected().unwrap(),
            sid.clone(),
            code.to_string()
        ),
        Err(LabError::SpacePassword)
    ));
    let private_account = recovered
        .open_protected(recovered.begin_protected().unwrap(), sid, password.into())
        .unwrap();
    wait_for("the protected tab", || {
        private_account.current_visit(private.id.clone()).is_some()
    });
    let local = Session::managed(&root.path().join("another"), Arc::new(Store::default())).unwrap();
    choose(&local, Review, &code).unwrap();
    assert!(matches!(
        choose(&local, Next, ""),
        Err(LabError::RecoveryClosed)
    ));
    choose(&local, Cancel, "").unwrap();
    assert!(!local.sidebar().paired);
    no_secrets(
        root.path(),
        &[
            &setup,
            &code,
            password,
            "https://protected.test/",
            "https://separate.test/",
            "https://ordinary.test/",
        ],
    );
}
#[test]
fn direct_tls_review_shows_the_same_relay_id_before_either_device_connects() {
    use LinkCommand::*;
    use mellow_wire::{direct::Identity, link::Transport};
    let root = tempdir().unwrap();
    let service = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let listener = service.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let identity = Identity::from_seed(&[4; 32]).unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let endpoint = Transport::direct_endpoint(&host, identity.fingerprint()).unwrap();
    let label = Transport::direct_label(&endpoint).unwrap();
    let mut relay = Log::create(&root.path().join("relay.sqlite")).unwrap();
    let setup = relay.first_device(&endpoint, false).unwrap().encode();
    let create =
        |name| Session::managed(&root.path().join(name), Arc::new(MemoryStore::default())).unwrap();
    let desktop = create("desktop");
    choose(&desktop, Review, &setup).unwrap();
    let page = step(&desktop, LinkStep::First);
    assert_eq!(page.endpoint, label);
    assert!(page.endpoint.starts_with(&host) && !page.endpoint.contains("/v1/"));
    assert!(page.detail.contains("server ID"));
    service.spawn(mellow_relay::serve_direct(listener, relay, identity));
    let owner = choose(&desktop, Next, "").unwrap().unwrap();
    choose(&owner, Invite, "").unwrap();
    let card = step(&owner, LinkStep::Share);
    assert_eq!(card.endpoint, label);
    assert!(
        owner
            .device_link_qr(card.id.clone())
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    let code = Zeroizing::new(owner.device_link_text(card.id).unwrap());
    let phone = create("phone");
    choose(&phone, Review, &code).unwrap();
    assert_eq!(step(&phone, LinkStep::Review).endpoint, label);
    choose(&phone, Next, "").unwrap();
    let digits = Zeroizing::new(
        phone
            .device_link_text(step(&phone, LinkStep::Verify).id)
            .unwrap(),
    );
    choose(&owner, Next, "").unwrap();
    choose(&owner, Approve, &digits).unwrap();
    let peer = choose(&phone, Next, "").unwrap().unwrap();
    owner
        .open_url("".into(), "https://ridge.test/photo".into())
        .unwrap();
    wait_for("the first direct edit", || !peer.sidebar().rows.is_empty());
    assert_eq!(peer.sidebar().rows[0].url, "https://ridge.test/photo");
}
