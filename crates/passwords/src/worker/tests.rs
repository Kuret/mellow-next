use super::*;
use mellow_session::DeviceStorage;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(super) fn fixture() -> Result<PathBuf, Error> {
    // Only the test executable mounted by test-signin.py can use the
    // checksum-verified, SDK-free fixture. No fallback to a user install.
    if std::env::current_exe().ok().as_deref() != Some(std::path::Path::new("/worker")) {
        return Err(Error::Unavailable);
    }
    let bytes = std::fs::read("/fake").map_err(|_| Error::Io)?;
    let hash = std::fs::read_to_string("/fake.sha").map_err(|_| Error::Io)?;
    if Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        != hash
    {
        return Err(Error::Protocol);
    }
    Ok("/fake".into())
}

#[derive(Default)]
struct Memory(Mutex<HashMap<String, Vec<u8>>>);
impl DeviceStorage for Memory {
    fn protect(&self, slot: String, key: Vec<u8>) -> Option<Vec<u8>> {
        self.0.lock().unwrap().insert(slot, key);
        Some(vec![1])
    }
    fn recover(&self, slot: String, _: Vec<u8>) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(&slot).cloned()
    }
}
const SITE: &str = "https://login.example.test";
const OTHER: &str = "https://unrelated.test";
fn open(url: &str) -> Request {
    Request::Open { url: url.into() }
}
fn account(session: &Session, selector: &str) -> Uuid {
    let id = session.add_password_account(Some(selector.into())).unwrap();
    let settings = session.password_settings("").unwrap();
    let a = settings.accounts.iter().find(|a| a.id == id).unwrap();
    session.confirm_password_account(id, a.revision).unwrap();
    id
}
fn perform(worker: &mut Worker, session: &Arc<Session>, id: Uuid, request: Request) -> Outcome {
    let seq = worker.send(session.clone(), "", id, request)?;
    let limit = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some((token, result)) = worker.try_recv() {
            assert_eq!(token, seq);
            return result;
        }
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn revoked_binding_and_unconfirmed_selector_cannot_start_a_child() {
    let dir = tempfile::tempdir().unwrap();
    let session = Arc::new(Session::managed(dir.path(), Arc::new(Memory::default())).unwrap());
    let id = session.add_password_account(Some("test".into())).unwrap();
    let mut worker = Worker::default();
    assert_eq!(
        worker.send(session.clone(), "", id, open(SITE)),
        Err(Error::Denied)
    );
    let rev = session.password_settings("").unwrap().accounts[0].revision;
    session.confirm_password_account(id, rev).unwrap();
    let binding = Binding::new(&session, "", id).unwrap();
    assert_eq!(
        worker.send(session.clone(), "", id, open("http://insecure.test")),
        Err(Error::Invalid)
    );
    assert_eq!(
        worker.send(session.clone(), "", id, Request::Names(vec![])),
        Err(Error::Stale)
    );
    assert!(worker.slots.is_empty());
    session
        .rename_password_account(id, rev, Some("new".into()))
        .unwrap();
    assert!(matches!(binding.current(), Err(Error::Stale)));
    assert!(matches!(Binding::new(&session, "", id), Err(Error::Denied)));
}

#[test]
fn cached_names_follow_what_the_device_may_keep() {
    const WIDE: &str = "https://www.wide.test";
    const NARROW: &str = "https://one.narrow.test";
    let dir = tempfile::tempdir().unwrap();
    let memory = Arc::new(Memory::default());
    let session = Arc::new(Session::managed(dir.path(), memory.clone()).unwrap());
    let id = account(&session, "synthetic");
    let site = |origin: &str, behavior| Site {
        origin: origin.into(),
        behavior,
    };
    let store = |session: &Session| {
        let key = session.password_hint_key("", id).unwrap();
        let mut index = hints::Index::default();
        let sites = [
            site(WIDE, Behavior::Anywhere),
            site(NARROW, Behavior::Exact),
        ];
        index.extend(&key, &sites);
        let mut bytes = index.encode_named(None);
        for (url, wide, name) in [(WIDE, true, "wide-name"), (NARROW, false, "narrow-name")] {
            let mut shown = hints::Learned::default();
            shown.add(wide, name);
            let dest = policy::destination(url).unwrap();
            bytes = hints::learn(&bytes, &key, &dest, &shown).unwrap();
        }
        session.save_password_hints("", id, &bytes).unwrap();
    };
    let cached = |session: &Session, url| Worker::cached(session, "", id, url);
    let none = (false, Vec::new());

    // Websites is the default. Names are not read even if some were stored.
    store(&session);
    assert_eq!(cached(&session, WIDE), (true, vec![]));
    session
        .set_password_cache(PasswordCache::Usernames)
        .unwrap();
    assert_eq!(cached(&session, WIDE), none);
    store(&session);
    drop(session);
    // Windows locks part of the live database. Scan every file between sessions.
    assert!(check_profile(dir.path(), &["wide-name", "narrow-name", "wide.test"]) > 0);

    let session = Arc::new(Session::managed(dir.path(), memory).unwrap());
    assert_eq!(cached(&session, WIDE), (true, vec!["wide-name".into()]));
    assert_eq!(
        cached(&session, "https://other.wide.test/path"),
        (true, vec!["wide-name".into()])
    );
    assert_eq!(cached(&session, NARROW), (true, vec!["narrow-name".into()]));
    assert_eq!(cached(&session, "https://two.narrow.test"), none);
    assert_eq!(cached(&session, "http://www.wide.test"), none);
    assert_eq!(Worker::cached(&session, "", Uuid::new_v4(), WIDE), none);
    assert!(Worker::hint(&session, "", id, NARROW));
    assert!(!Worker::hint(&session, "", id, "https://two.narrow.test"));

    session.lock().unwrap();
    assert_eq!(cached(&session, WIDE), none);
    session.unlock().unwrap();
    assert_eq!(cached(&session, WIDE).1, ["wide-name"]);
    session.set_password_cache(PasswordCache::Off).unwrap();
    assert_eq!(cached(&session, WIDE), none);
    assert!(!Worker::hint(&session, "", id, WIDE));
}

/// The chooser reads names only for rows it shows. With the device set to
/// keep them, those names are there for the next visit.
fn isolated_names() {
    const SIBLING: &str = "https://sibling.example.test";
    let dir = tempfile::tempdir().unwrap();
    let memory = Arc::new(Memory::default());
    let session = Arc::new(Session::managed(dir.path(), memory.clone()).unwrap());
    let id = account(&session, "synthetic");
    let mut worker = Worker::default();
    let look = |worker: &mut Worker, session: &Arc<Session>, url: &str, query: Option<&str>| {
        let Reply::Opened { mut page, .. } = perform(worker, session, id, open(url)).unwrap()
        else {
            panic!()
        };
        if let Some(query) = query {
            let search = Request::Search {
                query: query.into(),
                cursor: 0,
            };
            let Reply::Page(found) = perform(worker, session, id, search).unwrap() else {
                panic!()
            };
            page = found;
        }
        let items = Vec::from_iter(page.items.iter().map(|i| i.reference.clone()));
        if !items.is_empty() {
            let Reply::Names(names) = perform(worker, session, id, Request::Names(items)).unwrap()
            else {
                panic!()
            };
            assert!(names[0].is_some());
        }
        worker.dismiss();
    };
    let cached = |session: &Session, url| Worker::cached(session, "", id, url);
    let name = || vec!["fixture-user".to_string()];

    look(&mut worker, &session, SITE, None);
    assert_eq!(cached(&session, SITE), (true, vec![]));
    session
        .set_password_cache(PasswordCache::Usernames)
        .unwrap();
    assert_eq!(cached(&session, SITE), (false, vec![]));
    // A name found by searching from another page is not kept for that page.
    look(&mut worker, &session, OTHER, Some("Fixture"));
    assert_eq!(cached(&session, SITE), (true, vec![]));
    assert_eq!(cached(&session, OTHER), (false, vec![]));
    look(&mut worker, &session, SITE, None);
    assert_eq!(cached(&session, SITE), (true, name()));
    assert_eq!(cached(&session, SIBLING), (true, name()));
    assert_eq!(cached(&session, OTHER), (false, vec![]));
    // Opening another page refreshes the websites and keeps these names.
    look(&mut worker, &session, OTHER, None);
    assert_eq!(cached(&session, SITE), (true, name()));
    worker.forget();
    drop(session);

    let session = Arc::new(Session::managed(dir.path(), memory).unwrap());
    assert_eq!(cached(&session, SITE), (true, name()));
    session.set_password_cache(PasswordCache::Websites).unwrap();
    assert_eq!(cached(&session, SITE), (false, vec![]));
    look(&mut worker, &session, SITE, None);
    assert_eq!(cached(&session, SITE), (true, vec![]));
    worker.forget();
    session.lock().unwrap();
    drop(session);
    assert!(check_profile(dir.path(), &[]) > 0);
}

fn get(item: ItemRef, url: &str, once: Option<&str>) -> Request {
    Request::Get {
        item,
        url: url.into(),
        roles: vec![Role::Password],
        fill_once: once.map(String::from),
    }
}
#[test]
#[ignore = "scripts/test-signin.py connector only"]
fn isolated_worker() {
    fixture().unwrap();
    isolated_names();
    let dir = tempfile::tempdir().unwrap();
    let memory = Arc::new(Memory::default());
    let session = Arc::new(Session::managed(dir.path(), memory.clone()).unwrap());
    let id = account(&session, "synthetic");
    let mut worker = Worker::default();
    assert!(!Worker::hint(&session, "", id, SITE));
    let Reply::Opened { page, .. } = perform(&mut worker, &session, id, open(SITE)).unwrap() else {
        panic!()
    };
    assert_eq!(page.items.len(), 1);
    let item = page.items[0].reference.clone();
    assert!(Worker::hint(&session, "", id, SITE));
    assert!(!Worker::hint(&session, "", id, OTHER));
    let Reply::Names(names) = perform(
        &mut worker,
        &session,
        id,
        Request::Names(vec![item.clone()]),
    )
    .unwrap() else {
        panic!()
    };
    assert!(names[0].is_some());
    let Reply::Values(values) =
        perform(&mut worker, &session, id, get(item.clone(), SITE, None)).unwrap()
    else {
        panic!()
    };
    assert_eq!(values.len(), 1);
    drop(values);
    let auth = worker.slots[&id].control.clone();
    worker.dismiss();
    assert_eq!(
        worker.send(session.clone(), "", id, get(item, SITE, None)),
        Err(Error::Stale)
    );
    let Reply::Opened { page, .. } = perform(&mut worker, &session, id, open(OTHER)).unwrap()
    else {
        panic!()
    };
    assert!(Arc::ptr_eq(&auth, &worker.slots[&id].control));
    assert!(page.items.is_empty());
    let last = worker.slots[&id].last;
    let Reply::Page(page) = perform(
        &mut worker,
        &session,
        id,
        Request::Search {
            query: "Fixture".into(),
            cursor: 0,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(worker.slots[&id].last, last);
    let item = page.items[0].reference.clone();
    assert!(matches!(
        perform(&mut worker, &session, id, get(item, OTHER, Some(SITE))),
        Ok(Reply::Values(_))
    ));
    assert!(!Worker::hint(&session, "", id, OTHER));
    let save = Request::Save {
        vault: "vault".into(),
        url: OTHER.into(),
        title: "saved-title-canary".into(),
        username: "saved-user-canary".into(),
        password: policy::generate(None, None).unwrap(),
    };
    assert!(matches!(
        perform(&mut worker, &session, id, save),
        Ok(Reply::Saved(_))
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !Worker::hint(&session, "", id, OTHER) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(Worker::hint(&session, "", id, SITE));
    let Reply::Opened { page, .. } = perform(&mut worker, &session, id, open(OTHER)).unwrap()
    else {
        panic!()
    };
    assert_eq!(page.items.len(), 1);
    worker.forget();
    assert!(auth.check().is_err());
    drop(session);
    let session = Arc::new(Session::managed(dir.path(), memory).unwrap());
    assert!(Worker::hint(&session, "", id, OTHER));
    assert!(worker.slots.is_empty());
    perform(&mut worker, &session, id, open(SITE)).unwrap();
    assert!(!Worker::hint(&session, "", id, OTHER)); // fresh fake no longer has the added login
    let slow = account(&session, "slow");
    let Reply::Opened { page, .. } = perform(&mut worker, &session, slow, open(SITE)).unwrap()
    else {
        panic!()
    };
    let seq = worker
        .send(
            session.clone(),
            "",
            slow,
            get(page.items[0].reference.clone(), SITE, None),
        )
        .unwrap();
    thread::sleep(Duration::from_millis(40));
    let mut other = Worker::default();
    assert_eq!(
        other.send(session.clone(), "", id, open(SITE)),
        Err(Error::Busy)
    );
    session.lock().unwrap();
    assert!(matches!(worker.try_recv(),Some((s,Err(Error::Stale))) if s==seq));
    assert!(worker.slots.is_empty());
    assert!(!Worker::hint(&session, "", slow, SITE));
    drop(session);
    assert!(check_profile(dir.path(), &[]) > 0);
}

fn check_profile(dir: &std::path::Path, more: &[&str]) -> usize {
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            files += check_profile(&entry.path(), more);
        } else if kind.is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            let fixed = [
                SITE,
                OTHER,
                "fixture-user",
                "fixture-password",
                "fixture-seed",
                "saved-user-canary",
                "saved-secret-canary",
                "saved-title-canary",
            ];
            for marker in fixed.iter().chain(more) {
                let wide: Vec<_> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
                for pattern in [marker.as_bytes(), wide.as_slice()] {
                    assert!(!bytes.windows(pattern.len()).any(|part| part == pattern));
                }
            }
            files += 1;
        }
    }
    files
}

#[test]
#[ignore = "scripts/test-signin.py connector only"]
fn isolated_worker_save_failures() {
    fixture().unwrap();
    for mode in [
        "write-failure",
        "exit-after-save",
        "broken-receipt",
        "expired",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let session = Arc::new(Session::managed(dir.path(), Arc::new(Memory::default())).unwrap());
        let id = account(&session, mode);
        let mut worker = Worker::default();
        perform(&mut worker, &session, id, open(OTHER)).unwrap();
        assert!(!Worker::hint(&session, "", id, OTHER));
        let auth = worker.slots[&id].control.clone();
        let save = Request::Save {
            vault: "vault".into(),
            url: OTHER.into(),
            title: "saved-title-canary".into(),
            username: "saved-user-canary".into(),
            password: Secret::new(b"saved-secret-canary".to_vec()).unwrap(),
        };
        let result = if mode == "expired" {
            let seq = worker.send(session.clone(), "", id, save).unwrap();
            // The child has answered, but the UI has not yet taken the reply.
            let limit = Instant::now() + Duration::from_secs(8);
            while BUSY.load(Ordering::Acquire) {
                assert!(Instant::now() < limit);
                thread::sleep(Duration::from_millis(2));
            }
            worker.pending.as_mut().unwrap().deadline = Instant::now();
            let (token, outcome) = worker.try_recv().unwrap();
            assert_eq!(token, seq);
            outcome
        } else {
            perform(&mut worker, &session, id, save)
        };
        assert!(matches!(result, Err(Error::UnknownOutcome)), "{mode}");
        assert!(worker.try_recv().is_none() && worker.slots.is_empty());
        assert!(auth.check().is_err());
        if mode != "expired" {
            assert!(!Worker::hint(&session, "", id, OTHER));
        }
        session.lock().unwrap();
        drop(session);
        assert!(check_profile(dir.path(), &[]) > 0);
    }
}

#[test]
#[ignore = "scripts/test-signin.py timing only"]
fn timed_vaults() {
    // Measured at the worker boundary. No UI, renderer or real SDK calls.
    fixture().unwrap();
    fn p95(mut samples: Vec<Duration>) -> u128 {
        assert_eq!(samples.len(), 20);
        samples.sort_unstable();
        samples[18].as_millis()
    }
    for position in ["late", "early"] {
        let dir = tempfile::tempdir().unwrap();
        let session = Arc::new(Session::managed(dir.path(), Arc::new(Memory::default())).unwrap());
        let id = account(&session, &format!("timing-{position}"));
        let mut worker = Worker::default();
        let mut opens = Vec::new();
        let mut matches = Vec::new();
        let mut names = Vec::new();
        let mut reads = Vec::new();
        for _ in 0..20 {
            let start = Instant::now();
            let seq = worker.send(session.clone(), "", id, open(SITE)).unwrap();
            let mut first = None;
            let (page, load) = loop {
                if let Some((token, account, label)) = worker.matching_vault() {
                    assert!(token == seq && id == account && label == "Fixture" && first.is_none());
                    first = Some(start.elapsed());
                }
                if let Some((token, result)) = worker.try_recv() {
                    assert_eq!(token, seq);
                    let Reply::Opened { page, load } = result.unwrap() else {
                        panic!()
                    };
                    break (page, load);
                }
                assert!(start.elapsed() < Duration::from_secs(8));
                thread::sleep(Duration::from_millis(2));
            };
            let complete = start.elapsed();
            matches.push(first.unwrap_or(complete));
            opens.push(complete);
            assert!(!load.partial && load.vaults.len() == 2);
            assert_eq!(page.items.len(), 1);
            let item = page.items[0].reference.clone();
            let start = Instant::now();
            let Reply::Names(batch) = perform(
                &mut worker,
                &session,
                id,
                Request::Names(vec![item.clone()]),
            )
            .unwrap() else {
                panic!()
            };
            names.push(start.elapsed());
            assert!(batch[0].is_some());
            let start = Instant::now();
            let Reply::Values(values) =
                perform(&mut worker, &session, id, get(item, SITE, None)).unwrap()
            else {
                panic!()
            };
            reads.push(start.elapsed());
            assert_eq!(values.len(), 1);
            worker.dismiss();
        }
        println!(
            "\ntiming {position} n=20 first_ms={} open_ms={} names_ms={} get_ms={}",
            p95(matches),
            p95(opens),
            p95(names),
            p95(reads)
        );
    }
}
