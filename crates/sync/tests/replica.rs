use mellow_model::{Command, Conflict, HOME, Placement};
use mellow_sync::{Binding, Key, Replica};
use mellow_wire::{Entry, Id, Stream};
use std::path::Path;
use tempfile::tempdir;

fn stream() -> Stream {
    Stream {
        server: Id::new_v4(),
        epoch: Id::new_v4(),
        scope: Id::new_v4(),
    }
}
fn peer(s: Stream) -> Binding {
    Binding {
        device: Id::new_v4(),
        stream: s,
    }
}
fn memory(binding: Binding, key: &str) -> Replica {
    Replica::open(Path::new(":memory:"), binding, Key::decode(key).unwrap()).unwrap()
}
fn page(id: Id) -> Command {
    Command::Open {
        id,
        at: Placement::end(HOME),
        title: "violet-secret-canary".into(),
        url: "https://violet-secret-canary.test/".into(),
    }
}

#[test]
fn crash_replay_lost_receipt_and_private_local_files() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("a.db");
    let bind = peer(stream());
    let key = Key::generate().encode();
    let open = || Replica::open(&path, bind, Key::decode(&key).unwrap()).unwrap();
    let id = Id::new_v4();
    let mut a = open();
    let event = a.local(page(id)).unwrap();
    let entry = Entry {
        seq: 1,
        envelope: event.clone(),
    };
    assert_eq!(a.pending().unwrap(), std::slice::from_ref(&event));
    drop(a);
    let a = open();
    assert!(a.view().unwrap().tab(id).is_some());
    a.receipt(event.header.op, 1).unwrap();
    drop(a);
    let mut a = open();
    assert_eq!(a.pending_count().unwrap(), 1);
    assert!(a.check_head(bind.stream, 0).is_err());
    a.receive(entry.clone()).unwrap();
    a.checkpoint().unwrap();
    drop(a);
    let mut a = open();
    assert_eq!(a.last_edit(), Some(event.header.op));
    a.receive(entry).unwrap();
    assert!(a.pending().unwrap().is_empty());
    assert_eq!(a.local(Command::Close { id }).unwrap().header.counter, 2);
    assert!(Replica::open(&path, bind, Key::generate()).is_err());
    assert!(Replica::open(&path, peer(bind.stream), Key::decode(&key).unwrap()).is_err());
    for file in std::fs::read_dir(dir.path()).unwrap() {
        let bytes = std::fs::read(file.unwrap().path()).unwrap();
        for secret in ["violet-secret-canary", &key] {
            assert!(!bytes.windows(secret.len()).any(|v| v == secret.as_bytes()));
        }
    }
}

#[test]
fn a_locked_peer_receives_ciphertext_without_advancing_application() {
    let s = stream();
    let k = Key::generate().encode();
    let mut a = memory(peer(s), &k);
    let mut b = memory(peer(s), &k);
    b.lock();
    assert!(b.view().is_none());
    assert!(b.local(page(Id::new_v4())).is_err());
    b.receive(Entry {
        seq: 1,
        envelope: a.local(page(Id::new_v4())).unwrap(),
    })
    .unwrap();
    assert_eq!((b.received(), b.applied()), (1, 0));
    assert!(b.unlock(Key::generate()).is_err());
    assert!(b.view().is_none());
    b.unlock(Key::decode(&k).unwrap()).unwrap();
    assert_eq!(b.view(), a.view());
    assert_eq!(b.applied(), 1);
}

#[test]
fn gaps_bad_tags_reused_sequences_and_unknown_versions_stop_the_cursor() {
    let s = stream();
    let k = Key::generate().encode();
    let mut a = memory(peer(s), &k);
    let mut b = memory(peer(s), &k);
    let entry = Entry {
        seq: 1,
        envelope: a.local(page(Id::new_v4())).unwrap(),
    };
    let mut other = entry.clone();
    other.envelope.header.op = Id::new_v4();
    let mut future = entry.clone();
    future.envelope.header.version += 1;
    let mut forged = entry.clone();
    forged.envelope.sealed.push('a');
    for invalid in [
        Entry {
            seq: 2,
            ..entry.clone()
        },
        other.clone(),
        future,
        forged,
    ] {
        assert!(b.receive(invalid).is_err());
        assert_eq!(b.received(), 0);
    }
    b.receive(entry).unwrap();
    assert!(b.receive(other).is_err());
    assert_eq!(b.received(), 1);
}

#[test]
fn stale_local_values_remain_recoverable_across_checkpoint_and_rebase() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("b.db");
    let s = stream();
    let k = Key::generate().encode();
    let bind = peer(s);
    let mut a = memory(peer(s), &k);
    let open = || Replica::open(&path, bind, Key::decode(&k).unwrap()).unwrap();
    let mut b = open();
    let id = Id::new_v4();
    let entry = Entry {
        seq: 1,
        envelope: a.local(page(id)).unwrap(),
    };
    let prior = entry.envelope.header.op;
    a.receive(entry.clone()).unwrap();
    b.receive(entry).unwrap();
    let rename = |word: &str| Command::Rename {
        id,
        prior,
        title: word.into(),
    };
    let first = Entry {
        seq: 2,
        envelope: a.local(rename("Online")).unwrap(),
    };
    let offline = rename("Offline");
    let second = Entry {
        seq: 3,
        envelope: b.local(offline.clone()).unwrap(),
    };
    b.checkpoint().unwrap();
    drop(b);
    let mut b = open();
    b.receive(first.clone()).unwrap();
    assert_eq!(b.pending_count().unwrap(), 1);
    b.receive(second.clone()).unwrap();
    a.receive(first).unwrap();
    a.receive(second).unwrap();
    b.checkpoint().unwrap();
    drop(b);
    let b = open();
    assert_eq!(b.view(), a.view());
    assert_eq!(b.pending_count().unwrap(), 0);
    assert_eq!(b.lost().unwrap()[0].reason, Conflict::Stale);
    assert_eq!(b.lost().unwrap()[0].command, offline);
}
#[test]
fn a_missing_earlier_outbox_row_is_never_silently_skipped() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("client.sqlite");
    let binding = peer(stream());
    let key = Key::generate().encode();
    let open = || Replica::open(&path, binding, Key::decode(&key).unwrap());
    let mut client = open().unwrap();
    for _ in 0..3 {
        client.local(page(Id::new_v4())).unwrap();
    }
    client.checkpoint().unwrap();
    drop(client);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DELETE FROM journal WHERE local_counter=2", [])
        .unwrap();
    drop(db);
    assert!(open().is_err());
}

#[test]
fn process_exit_on_either_side_of_commit_recovers_only_complete_edits() {
    const CHILD: &str = "MELLOW_TEST_CRASH_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        // The parent provisions only a disposable synthetic stream.
        let root = Path::new(&path);
        let (binding, key): (Binding, String) =
            serde_json::from_slice(&std::fs::read(root.join("fixture.json")).unwrap()).unwrap();
        let db_path = root.join("local.sqlite");
        let mut replica = Replica::open(&db_path, binding, Key::decode(&key).unwrap()).unwrap();
        replica.local(page(Id::from_u128(71))).unwrap();
        let db = rusqlite::Connection::open(db_path).unwrap();
        db.execute_batch("BEGIN IMMEDIATE; DELETE FROM journal; UPDATE identity SET counter=0;")
            .unwrap();
        // Intentionally skip destructors and connection close.
        std::process::exit(41);
    }
    let dir = tempdir().unwrap();
    let binding = peer(stream());
    let secret = Key::generate().encode();
    std::fs::write(
        dir.path().join("fixture.json"),
        serde_json::to_vec(&(binding, &secret)).unwrap(),
    )
    .unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_exit_on_either_side_of_commit_recovers_only_complete_edits",
        ])
        .env(CHILD, dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(41));
    let replica = Replica::open(
        &dir.path().join("local.sqlite"),
        binding,
        Key::decode(&secret).unwrap(),
    )
    .unwrap();
    assert!(replica.view().unwrap().tab(Id::from_u128(71)).is_some());
    assert_eq!(replica.pending().unwrap()[0].header.counter, 1);
    assert_eq!(replica.pending_count().unwrap(), 1);
}
#[test]
fn a_durable_receipt_reserves_its_position_even_before_replay() {
    let dir = tempdir().unwrap();
    let stream = stream();
    let key = Key::generate().encode();
    let device = peer(stream);
    let path = dir.path().join("client.sqlite");
    let open = || Replica::open(&path, device, Key::decode(&key).unwrap()).unwrap();
    let mut local = open();
    let mut remote = memory(peer(stream), &key);
    let ours = local.local(page(Id::new_v4())).unwrap();
    let next = local.local(page(Id::new_v4())).unwrap();
    local.receipt(ours.header.op, 1).unwrap();
    drop(local);

    let mut local = open();
    local.lock();
    let other = remote.local(page(Id::new_v4())).unwrap();
    assert!(
        local
            .receive(Entry {
                seq: 1,
                envelope: other.clone()
            })
            .is_err()
    );
    assert_eq!(local.received(), 0);
    assert_eq!(local.pending_count().unwrap(), 2);
    assert!(local.receipt(next.header.op, 1).is_err());
    local
        .receive(Entry {
            seq: 1,
            envelope: ours,
        })
        .unwrap();
    local
        .receive(Entry {
            seq: 2,
            envelope: other,
        })
        .unwrap();
    assert!(local.receipt(next.header.op, 2).is_err());
    local.receipt(next.header.op, 3).unwrap();
    local
        .receive(Entry {
            seq: 3,
            envelope: next,
        })
        .unwrap();
    local.unlock(Key::decode(&key).unwrap()).unwrap();
    assert_eq!(local.received(), 3);
    assert_eq!(local.pending_count().unwrap(), 0);
    assert_eq!(local.view().unwrap().nodes.len(), 3);
}
#[test]
fn local_records_never_enter_the_outbox_or_cross_the_lock_boundary() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("local.db");
    let binding = peer(stream());
    let key = Key::generate().encode();
    let open = || Replica::open(&path, binding, Key::decode(&key).unwrap()).unwrap();
    let mut r = open();
    let canary = "a-private-browser-action";
    assert!(r.read_local::<String>(1).unwrap().is_empty());
    r.write_local(1, &canary).unwrap();
    r.checkpoint().unwrap();
    assert!(r.pending().unwrap().is_empty());
    assert_eq!(r.received(), 0);
    r.lock();
    assert!(r.read_local::<String>(1).is_err());
    assert!(r.write_local(1, &"").is_err());
    drop(r);
    let r = open();
    assert_eq!(r.read_local::<String>(1).unwrap(), canary);
    drop(r);
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(canary.len()).any(|s| s == canary.as_bytes()));
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE local_state SET slot=3 WHERE slot=1", [])
        .unwrap();
    let r = open();
    assert!(r.read_local::<String>(3).is_err());
    assert!(r.pending().unwrap().is_empty());
}
#[test]
fn the_recovery_record_and_pending_edit_commit_together() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("ui.db");
    let binding = peer(stream());
    let key = Key::generate().encode();
    let open = || Replica::open(&path, binding, Key::decode(&key).unwrap()).unwrap();
    let id = Id::new_v4();
    let mut r = open();
    r.local(page(id)).unwrap();
    let close = |r: &mut Replica| {
        r.local_with(5, |_, prior: &mut String| {
            *prior = "closed".into();
            Ok(Command::Close { id })
        })
    };
    let sqlite = rusqlite::Connection::open(&path).unwrap();
    sqlite.execute_batch("CREATE TRIGGER reject_close BEFORE INSERT ON journal BEGIN SELECT RAISE(FAIL,'test'); END;").unwrap();
    assert!(close(&mut r).is_err());
    assert_eq!(r.read_local::<String>(5).unwrap(), "");
    assert!(r.view().unwrap().tab(id).is_some());
    sqlite.execute_batch("DROP TRIGGER reject_close").unwrap();
    close(&mut r).unwrap();
    drop(r);
    let r = open();
    assert_eq!(r.read_local::<String>(5).unwrap(), "closed");
    assert_eq!(r.pending_count().unwrap(), 2);
    assert!(r.view().unwrap().tab(id).is_none());
}
#[test]
fn clearing_local_records_keeps_settings_and_pending_edits() {
    let dir = tempdir().unwrap();
    let mut r = Replica::open(
        &dir.path().join("history.db"),
        peer(stream()),
        Key::generate(),
    )
    .unwrap();
    for i in [1, 2, 3, 33, 34] {
        r.write_local(i, &i).unwrap();
    }
    let id = Id::new_v4();
    r.local(page(id)).unwrap();
    r.forget_local(2..=33).unwrap();
    for i in [1, 34] {
        assert_eq!(r.read_local::<u32>(i).unwrap(), i);
    }
    for i in [2, 3, 33] {
        assert_eq!(r.read_local::<u32>(i).unwrap(), 0);
    }
    assert_eq!(r.pending().unwrap().len(), 1);
    assert!(r.view().unwrap().tab(id).is_some());
    r.lock();
    assert!(r.forget_local(1..=34).is_err());
}
