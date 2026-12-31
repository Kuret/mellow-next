use super::*;
use crate::{Binding, Session, Stream};
use std::collections::BTreeMap;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tempfile::tempdir;

#[derive(Default)]
pub(crate) struct MemoryStore {
    fail_read: AtomicBool,
    keys: Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>,
}

impl DeviceStorage for MemoryStore {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>> {
        assert_eq!(key.len(), 43);
        assert!(
            self.keys
                .lock()
                .unwrap()
                .insert(slot, Zeroizing::new(key))
                .is_none()
        );
        Some(vec![1, 4, 9])
    }
    fn recover(&self, slot: String, wrapped: Vec<u8>) -> Option<Vec<u8>> {
        if self.fail_read.load(Ordering::SeqCst) || wrapped != [1, 4, 9] {
            return None;
        }
        self.keys.lock().unwrap().get(&slot).map(|key| key.to_vec())
    }
}

fn incoming_profile() -> Profile {
    Profile {
        endpoint: "ws://127.0.0.1:1/v1/live".into(),
        token: Key::generate().encode(),
        binding: Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        },
        key: Key::generate().encode(),
    }
}

#[test]
fn managed_files_and_their_temporary_copies_never_contain_device_secrets() {
    let dir = tempdir().unwrap();
    let vault = Arc::new(MemoryStore::default());
    let root = Session::managed(dir.path(), vault.clone()).unwrap();
    let local = root.device_profile().unwrap();
    let incoming = incoming_profile();
    root.open_url(String::new(), "https://local.test/".into())
        .unwrap();
    let source = tempdir().unwrap();
    let path = source.path().join("account.json");
    let raw = serde_json::to_vec(&incoming).unwrap();
    fs::write(&path, &raw).unwrap();
    let paired = root.import_file(&path).unwrap();
    assert!(paired.sidebar().paired && paired.sidebar().rows.is_empty());
    assert!(fs::read(path).unwrap() == raw);
    assert!(root.pair_profile(raw.clone()).is_err());
    assert!(paired.pair_profile(raw).is_err());
    let tab = paired
        .open_url(String::new(), "https://other.test/".into())
        .unwrap();
    paired.lock().unwrap();
    vault.fail_read.store(true, Ordering::SeqCst);
    assert!(paired.unlock().is_err() && paired.sidebar().locked);
    vault.fail_read.store(false, Ordering::SeqCst);
    paired.unlock().unwrap();
    drop((paired, root));
    assert!(Session::desktop(dir.path(), None).is_err());
    assert!(Session::managed(dir.path(), Arc::new(MemoryStore::default())).is_err());
    let paired = Session::managed(dir.path(), vault.clone()).unwrap();
    assert_eq!(paired.sidebar().rows[0].id, tab.id);
    assert!(paired.device_profile().unwrap().key == incoming.key);
    let keys = vault.keys.lock().unwrap();
    assert_eq!(keys.len(), 2);
    for file in fs::read_dir(dir.path()).unwrap().flatten() {
        let data = crate::tests::profile_bytes(&file.path()).unwrap();
        for secret in [
            &incoming.token,
            &incoming.key,
            &local.key,
            &incoming.endpoint,
        ] {
            assert!(
                !data
                    .windows(secret.len())
                    .any(|part| part == secret.as_bytes())
            );
        }
        for key in keys.values() {
            assert!(!data.windows(key.len()).any(|part| part == key.as_slice()));
        }
    }
}

#[test]
fn fail_closed_on_unavailable_storage_corrupt_records_or_changed_role() {
    let dir = tempdir().unwrap();
    let vault = Arc::new(MemoryStore::default());
    vault.fail_read.store(true, Ordering::SeqCst);
    assert!(Session::managed(dir.path(), vault.clone()).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    vault.fail_read.store(false, Ordering::SeqCst);
    let root = Session::managed(dir.path(), vault.clone()).unwrap();
    let path = dir.path().join("local.mellow.json");
    let record = fs::read(&path).unwrap();
    let paired = dir.path().join("paired.mellow.json");
    vault.fail_read.store(true, Ordering::SeqCst);
    let raw = serde_json::to_vec(&incoming_profile()).unwrap();
    assert!(root.pair_profile(raw).is_err() && !paired.exists());
    assert!(!root.sidebar().paired);
    drop(root);
    vault.fail_read.store(false, Ordering::SeqCst);
    fs::copy(&path, &paired).unwrap();
    assert!(Session::managed(dir.path(), vault.clone()).is_err());
    fs::remove_file(paired).unwrap();
    let mut broken = serde_json::from_slice::<Record>(&record).unwrap();
    broken.wrapped.clear();
    let corrupt = serde_json::to_vec(&broken).unwrap();
    fs::write(&path, &corrupt).unwrap();
    assert!(Session::managed(dir.path(), vault).is_err());
    assert_eq!(fs::read(&path).unwrap(), corrupt);
}

#[test]
fn migration_checks_existing_writers_keys_and_both_profile_roles() {
    let dir = tempdir().unwrap();
    let vault = Arc::new(MemoryStore::default());
    let root = Session::desktop(dir.path(), None).unwrap();
    let local = dir.path().join("local.mellow.json");
    let raw = fs::read(&local).unwrap();
    assert!(Session::managed(dir.path(), vault.clone()).is_err());
    assert!(vault.keys.lock().unwrap().is_empty());
    drop(root);
    let mut changed = parse(&raw).unwrap();
    changed.key = Key::generate().encode();
    fs::write(&local, serde_json::to_vec(&changed).unwrap()).unwrap();
    assert!(Session::managed(dir.path(), vault.clone()).is_err());
    assert!(vault.keys.lock().unwrap().is_empty());
    fs::write(&local, &raw).unwrap();
    let root = Session::desktop(dir.path(), None).unwrap();
    let old = incoming_profile();
    let paired = root
        .pair_profile(serde_json::to_vec(&old).unwrap())
        .unwrap();
    let visit = paired
        .open_url(String::new(), "https://saved.test/".into())
        .unwrap();
    drop((paired, root));
    vault.fail_read.store(true, Ordering::SeqCst);
    assert!(Session::managed(dir.path(), vault.clone()).is_err());
    assert!(Session::desktop(dir.path(), None).unwrap().sidebar().paired);
    vault.fail_read.store(false, Ordering::SeqCst);
    let paired = Session::managed(dir.path(), vault.clone()).unwrap();
    assert_eq!(paired.sidebar().rows[0].id, visit.id);
    assert!(paired.device_profile().unwrap().token == old.token);
    assert!(parse(&fs::read(&local).unwrap()).is_err());
    let storage = Storage::Device(vault.clone());
    let original = storage.load(&local, false, false).unwrap();
    assert!(original.profile.key == parse(&raw).unwrap().key);
    assert!(storage.load(&local, true, false).is_err());
    let old_count = vault.keys.lock().unwrap().len();
    drop(paired);
    let _next = Session::managed(dir.path(), vault.clone()).unwrap();
    assert_eq!(vault.keys.lock().unwrap().len(), old_count);
}
