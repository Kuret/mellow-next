use mellow_relay::{Commit, Log, credential_digest};
use mellow_wire::*;
use std::fs;
use tempfile::tempdir;

fn envelope(device: Id, stream: Stream, counter: u64) -> Envelope {
    Envelope {
        header: Header {
            stream,
            author: device,
            counter,
            version: VERSION,
            op: Id::new_v4(),
        },
        sealed: "x".repeat(60),
    }
}

#[test]
fn retry_after_commit_returns_original_receipt_and_cannot_rewrite_payload() {
    let root = tempdir().unwrap();
    let path = root.path().join("relay.sqlite");
    assert!(Log::open(&path).is_err());
    let mut log = Log::create(&path).unwrap();
    let stream = log.add_stream().unwrap();
    let (a, token) = log.enroll(stream).unwrap();
    let (b, _) = log.enroll(stream).unwrap();
    assert_eq!(
        log.authenticate(&credential_digest(&token)).unwrap(),
        Some(a)
    );
    let event = envelope(a, stream, 1);
    let first = log.append(a, stream, event.clone()).unwrap().unwrap();
    assert!(matches!(first, Commit::Fresh(Entry { seq: 1, .. })));
    drop(log);
    let mut log = Log::open(&path).unwrap();
    assert!(matches!(
        log.append(a, stream, event.clone()).unwrap(),
        Ok(Commit::Duplicate(1))
    ));
    let mut changed = event.clone();
    changed.sealed = "z".repeat(60);
    assert!(matches!(
        log.append(a, stream, changed).unwrap(),
        Err(Stop::Invalid)
    ));
    assert!(matches!(
        log.append(a, stream, envelope(a, stream, 1)).unwrap(),
        Err(Stop::Invalid)
    ));
    assert!(matches!(
        log.append(a, stream, envelope(a, stream, 3)).unwrap(),
        Err(Stop::Invalid)
    ));
    assert!(matches!(
        log.append(b, stream, event.clone()).unwrap(),
        Err(Stop::Invalid)
    ));
    assert_eq!(
        log.read(b, stream, 0, 1).unwrap().unwrap(),
        [Entry {
            seq: 1,
            envelope: event
        }]
    );
    assert!(Log::create(&path).is_err());
    drop(log);
    assert!(
        !fs::read(path)
            .unwrap()
            .windows(token.len())
            .any(|x| x == token.as_bytes())
    );
}

#[test]
fn backup_revocation_and_stream_boundaries_fail_closed() {
    let root = tempdir().unwrap();
    let path = root.path().join("relay.sqlite");
    let backup = root.path().join("backup.sqlite");
    let mut log = Log::create(&path).unwrap();
    let one = log.add_stream().unwrap();
    let two = log.add_stream().unwrap();
    let (a, token) = log.enroll(one).unwrap();
    assert_eq!(log.follow(a, two, 0).unwrap(), Err(Stop::Access));
    assert_eq!(
        log.follow(
            a,
            Stream {
                epoch: Id::new_v4(),
                ..one
            },
            0
        )
        .unwrap(),
        Err(Stop::WrongStream)
    );
    log.append(a, one, envelope(a, one, 1)).unwrap().unwrap();
    log.backup(&backup).unwrap();
    log.append(a, one, envelope(a, one, 2)).unwrap().unwrap();
    let restored = Log::open(&backup).unwrap();
    assert_eq!(restored.follow(a, one, 2).unwrap(), Err(Stop::Rollback));
    assert_eq!(
        restored.read(a, one, 0, 1).unwrap().unwrap(),
        log.read(a, one, 0, 1).unwrap().unwrap()
    );
    log.revoke(a).unwrap();
    assert_eq!(log.authenticate(&credential_digest(&token)).unwrap(), None);
    assert_eq!(log.read(a, one, 0, 2).unwrap(), Err(Stop::Access));
    assert!(matches!(
        log.append(a, one, envelope(a, one, 3)).unwrap(),
        Err(Stop::Access)
    ));
}
#[test]
fn an_expired_prefix_is_reported_instead_of_skipping_to_the_next_edit() {
    let root = tempdir().unwrap();
    let path = root.path().join("synthetic.sqlite");
    let mut log = Log::create(&path).unwrap();
    let stream = log.add_stream().unwrap();
    let (a, _) = log.enroll(stream).unwrap();
    for n in 1..=3 {
        log.append(a, stream, envelope(a, stream, n))
            .unwrap()
            .unwrap();
    }
    drop(log);
    let file = rusqlite::Connection::open(&path).unwrap();
    file.execute("DELETE FROM log WHERE seq = 1", []).unwrap();
    drop(file);
    let log = Log::open(&path).unwrap();
    assert_eq!(log.read(a, stream, 0, 3).unwrap(), Err(Stop::Expired));
    assert_eq!(log.read(a, stream, 1, 3).unwrap().unwrap().len(), 2);
}
#[test]
fn existing_rosters_survive_an_atomic_upgrade_from_the_original_schema() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("v1.sqlite");
    let server = Id::new_v4();
    let stream = Stream {
        server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let device = Id::new_v4();
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(include_str!("../src/schema.sql")).unwrap();
        db.execute("INSERT INTO server VALUES(1,?)", [server.to_string()])
            .unwrap();
        db.execute(
            "INSERT INTO streams VALUES(?,?,0)",
            [stream.scope.to_string(), stream.epoch.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO devices VALUES(?,zeroblob(32),0)",
            [device.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO members VALUES(?,?)",
            [device.to_string(), stream.scope.to_string()],
        )
        .unwrap();
    }
    for _ in 0..2 {
        let log = Log::open(&path).unwrap();
        assert_eq!(log.server, server);
        assert_eq!(log.follow(device, stream, 0).unwrap(), Ok(0));
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM scopes", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
}
