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
        let data = fs::read(path).unwrap();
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
