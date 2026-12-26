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
