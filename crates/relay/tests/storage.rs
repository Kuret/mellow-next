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
        9
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM recovery", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM delivery", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM scopes", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
}
#[test]
fn separate_streams_inherit_only_their_own_current_roster() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("relay.sqlite");
    let mut db = Log::create(&path).unwrap();
    let a = db.add_stream().unwrap();
    let b = db.add_stream().unwrap();
    let child = Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..a
    };
    let (owner, _) = db.enroll(a).unwrap();
    let (stranger, _) = db.enroll(b).unwrap();
    assert_eq!(
        db.follow_space(stranger, a, child, 0, true).unwrap(),
        Err(Stop::Access)
    );
    assert_eq!(
        db.follow_space(owner, a, child, 0, false).unwrap(),
        Err(Stop::Rollback)
    );
    assert_eq!(
        db.follow_space(owner, a, child, 1, true).unwrap(),
        Err(Stop::Rollback)
    );
    assert_eq!(
        db.follow_space(owner, a, b, 0, true).unwrap(),
        Err(Stop::WrongStream)
    );
    let stale = Stream {
        epoch: Id::new_v4(),
        ..a
    };
    assert_eq!(
        db.follow_space(owner, stale, child, 0, true).unwrap(),
        Err(Stop::WrongStream)
    );
    for _ in 0..2 {
        assert_eq!(db.follow_space(owner, a, child, 0, true).unwrap(), Ok(0));
    }
    assert!(db.enroll(child).is_err());
    let nested = Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..a
    };
    assert_eq!(
        db.follow_space(owner, child, nested, 0, true).unwrap(),
        Err(Stop::Access)
    );
    assert_eq!(
        db.follow_space(stranger, b, child, 0, true).unwrap(),
        Err(Stop::WrongStream)
    );
    for stream in [a, child] {
        assert!(matches!(
            db.append(owner, stream, envelope(owner, stream, 1))
                .unwrap(),
            Ok(Commit::Fresh(Entry { seq: 1, .. }))
        ));
    }
    let (joined, _) = db.enroll(a).unwrap();
    assert_eq!(db.follow_space(joined, a, child, 0, false).unwrap(), Ok(1));
    assert_eq!(
        db.read(joined, child, 0, 1).unwrap().unwrap()[0]
            .envelope
            .header
            .stream,
        child
    );
    for device in [owner, stranger] {
        if device == owner {
            db.revoke(owner).unwrap();
        }
        assert_eq!(db.read(device, child, 0, 1).unwrap(), Err(Stop::Access));
        assert!(matches!(
            db.append(device, child, envelope(device, child, 2))
                .unwrap(),
            Err(Stop::Access)
        ));
        assert_eq!(
            db.follow_space(device, a, child, 0, true).unwrap(),
            Err(Stop::Access)
        );
    }
    drop(db);
    let mut log = Log::open(&path).unwrap();
    assert_eq!(log.follow(joined, child, 0).unwrap(), Ok(1));
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE streams SET epoch=? WHERE scope=?",
        [stale.epoch.to_string(), a.scope.to_string()],
    )
    .unwrap();
    assert_eq!(log.follow(joined, child, 0).unwrap(), Err(Stop::Access));
    assert_eq!(
        log.follow_space(joined, stale, child, 0, true).unwrap(),
        Err(Stop::WrongStream)
    );
}
#[test]
fn old_streams_gain_no_registration_authority() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("v2.sqlite");
    let server = Id::new_v4();
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(include_str!("../src/schema.sql")).unwrap();
        db.execute_batch(include_str!("../src/scopes.sql")).unwrap();
        db.execute("INSERT INTO server VALUES(1,?)", [server.to_string()])
            .unwrap();
        db.execute(
            "INSERT INTO streams VALUES(?,?,42)",
            [Id::new_v4().to_string(), Id::new_v4().to_string()],
        )
        .unwrap();
    }
    for _ in 0..2 {
        assert_eq!(Log::open(&path).unwrap().server, server);
        let db = rusqlite::Connection::open(&path).unwrap();
        for table in [
            "personal_sync",
            "invitations",
            "admissions",
            "retired_invites",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, u32>(0))
                    .unwrap(),
                0
            );
        }
        assert_eq!(
            db.query_row("SELECT head FROM streams", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            42
        );
    }
}
#[test]
fn standalone_backup_is_private_verified_and_immutable() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let live = dir.path().join("live.sqlite");
    let file = dir.path().join("snapshot.sqlite");
    let mut log = Log::create(&live)?;
    let parent = log.add_stream()?;
    let child = Stream {
        server: parent.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let (a, _) = log.enroll(parent)?;
    let (b, _) = log.enroll(parent)?;
    log.follow_space(a, parent, child, 0, true)?.unwrap();
    for stream in [parent, child] {
        for counter in 1..=4 {
            for device in [a, b] {
                log.append(device, stream, envelope(device, stream, counter))?
                    .unwrap();
            }
        }
    }
    log.revoke(a)?;
    assert!(Log::verify_backup(&live).is_err());
    assert!(log.backup(&live).is_err());
    for name in ["another-wal", "another-shm", "another-journal"] {
        let path = dir.path().join(name);
        assert!(log.backup(&path).is_err() && !path.exists());
    }
    let wal = dir.path().join("snapshot.sqlite-wal");
    fs::write(&wal, "keep")?;
    assert!(log.backup(&file).is_err() && !file.exists());
    assert_eq!(fs::read_to_string(&wal)?, "keep");
    fs::remove_file(&wal)?;
    log.backup(&file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o600);
    }
    let bytes = fs::read(&file)?;
    assert_eq!(
        Log::verify_backup(&file)?,
        mellow_relay::Snapshot {
            server: log.server,
            streams: 2,
            entries: 16
        }
    );
    log.append(b, child, envelope(b, child, 5))?.unwrap();
    assert!(log.backup(&file).is_err());
    assert_eq!(fs::read(&file)?, bytes);
    assert!(!wal.exists());
    fs::write(&wal, "keep")?;
    assert!(Log::verify_backup(&file).is_err());
    assert_eq!(fs::read_to_string(&wal)?, "keep");
    fs::remove_file(wal)?;
    let restored = Log::open(&file)?;
    assert_eq!(restored.follow(b, child, 8)?, Ok(8));
    assert_eq!(restored.follow(a, parent, 0)?, Err(Stop::Access));
    Ok(())
}

#[test]
fn logical_corruption_is_detected_before_a_backup_is_published() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = dir.path().join("live.sqlite");
    let mut log = Log::create(&db)?;
    let stream = log.add_stream()?;
    let (a, _) = log.enroll(stream)?;
    for index in 1..=3 {
        log.append(a, stream, envelope(a, stream, index))?.unwrap();
    }
    let snapshot = dir.path().join("check.sqlite");
    log.backup(&snapshot)?;
    let file = dir.path().join("copy.sqlite");
    for statement in [
        "PRAGMA user_version=1",
        "UPDATE server SET id='00000000-0000-0000-0000-000000000000'",
        "UPDATE streams SET head=4",
        "UPDATE streams SET epoch='00000000-0000-0000-0000-000000000001'",
        "DELETE FROM log WHERE seq=2",
        "UPDATE log SET envelope=(SELECT envelope FROM log WHERE seq=2) WHERE seq=1",
        "UPDATE log SET envelope=x'3a' WHERE seq=2",
        "UPDATE log SET counter=9 WHERE seq=2",
        "DROP TABLE recovery",
        "DELETE FROM devices",
    ] {
        fs::copy(&snapshot, &file)?;
        let connection = rusqlite::Connection::open(&file)?;
        connection.execute_batch("PRAGMA foreign_keys=OFF")?;
        connection.execute_batch(statement)?;
        drop(connection);
        let before = fs::read(&file)?;
        assert!(Log::verify_backup(&file).is_err(), "{statement}");
        assert_eq!(fs::read(&file)?, before);
    }
    fs::write(&file, b"SQLite format 3")?;
    assert!(Log::verify_backup(&file).is_err());
    fs::remove_file(&file)?;
    rusqlite::Connection::open(&db)?.execute("UPDATE streams SET head=19", [])?;
    let before = fs::read_dir(dir.path())?.count();
    assert!(log.backup(&file).is_err());
    assert!(!file.exists());
    assert_eq!(fs::read_dir(dir.path())?.count(), before);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_backup_path_cannot_replace_a_symlink() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let log = Log::create(&dir.path().join("live.sqlite"))?;
    let alias = dir.path().join("alias");
    let destination = dir.path().join("preserve");
    std::os::unix::fs::symlink(&destination, &alias)?;
    assert!(log.backup(&alias).is_err());
    assert!(alias.is_symlink() && !destination.exists());
    Ok(())
}
#[test]
fn existing_backups_remain_readable_across_the_transport_migration() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let db = dir.path().join("relay.sqlite");
    let mut log = Log::create(&db)?;
    let server = log.server;
    log.first_device("wss://private.test/v1/live", false)?;
    drop(log);
    let old = rusqlite::Connection::open(&db)?;
    old.execute_batch("DROP TABLE retired_relay_keys; DROP TABLE join_checkpoint; ALTER TABLE server DROP COLUMN direct_pin; PRAGMA user_version=6; PRAGMA journal_mode=DELETE;")?;
    drop(old);
    assert_eq!(Log::verify_backup(&db)?.server, server);
    assert_eq!(Log::open(&db)?.server, server);
    let updated = rusqlite::Connection::open(&db)?;
    assert!(
        updated.query_row("SELECT direct_pin IS NULL FROM server", [], |row| row
            .get::<_, bool>(0))?
    );
    Ok(())
}
#[test]
fn adding_a_checkpoint_cache_preserves_existing_backups_and_receipts() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("relay.sqlite");
    let mut relay = Log::create(&path)?;
    let stream = relay.add_stream()?;
    let (writer, _) = relay.enroll(stream)?;
    let original = envelope(writer, stream, 1);
    relay.append(writer, stream, original.clone())?.unwrap();
    drop(relay);
    let old = rusqlite::Connection::open(&path)?;
    old.execute_batch(
        "DROP TABLE retired_relay_keys; DROP TABLE join_checkpoint; PRAGMA user_version=7; PRAGMA journal_mode=DELETE;",
    )?;
    drop(old);
    assert_eq!(Log::verify_backup(&path)?.entries, 1);
    let mut upgraded = Log::open(&path)?;
    assert_eq!(upgraded.follow(writer, stream, 0)?, Ok(1));
    assert!(matches!(
        upgraded.append(writer, stream, original)?.unwrap(),
        Commit::Duplicate(1)
    ));
    let db = rusqlite::Connection::open(&path)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM join_checkpoint", [], |row| row
            .get::<_, usize>(0))?,
        0
    );
    let next = dir.path().join("current.sqlite");
    upgraded.backup(&next)?;
    assert_eq!(Log::verify_backup(&next)?.entries, 1);
    Ok(())
}
#[test]
fn old_direct_installations_start_with_no_retired_keys() -> anyhow::Result<()> {
    use mellow_wire::link::Transport;
    let dir = tempdir()?;
    let path = dir.path().join("live.sqlite");
    let endpoint = Transport::direct_endpoint("localhost:8443", [7; 32]).unwrap();
    let mut relay = Log::create(&path)?;
    let server = relay.server;
    relay.first_device(&endpoint, false)?;
    drop(relay);
    rusqlite::Connection::open(&path)?.execute_batch(
        "DROP TABLE retired_relay_keys; PRAGMA user_version=8; PRAGMA journal_mode=DELETE;",
    )?;
    assert_eq!(Log::verify_backup(&path)?.server, server);
    for _ in 0..2 {
        let relay = Log::open(&path)?;
        assert_eq!(relay.transport()?, Transport::Direct([7; 32]));
        let db = rusqlite::Connection::open(&path)?;
        assert_eq!(
            db.query_row("SELECT count(*) FROM retired_relay_keys", [], |r| r
                .get::<_, usize>(0))?,
            0
        );
    }
    Ok(())
}
