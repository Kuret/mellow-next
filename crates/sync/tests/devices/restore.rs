//! Trusted-device restore drill. All credentials, websites and storage are
//! disposable. Registration and replay after restore use the real sockets.
use super::{Connection, Peer, Revision, Stream, TcpListener, page, router, setup, tempdir, until};
use anyhow::Result;
use mellow_model::{Command, Id, ProtectedSpace};
use mellow_relay::{Log, credential_digest};
use mellow_sync::{
    Client, Key,
    devices::{Backup, DeviceError, Recovering},
    restore::{PasswordRequest, SpaceKeys, SpaceLabel, save_space_key},
};
use mellow_wire::link::LinkCode;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

const SECRET: &str = "local hiking observations";
const NEXT: &str = "wss://restore.test/v1/live";

async fn reserve(peer: &Peer) -> String {
    let mut slot = Backup::new(&peer.client).unwrap();
    slot.reserve(&peer.client, &peer.profile).await.unwrap();
    slot.code().unwrap().to_owned()
}

fn child(peer: &Peer, entry: &ProtectedSpace) -> Stream {
    Stream {
        server: peer.profile.binding.stream.server,
        scope: entry.id,
        epoch: entry.epoch,
    }
}

async fn settle(client: &Client, expected: u64) {
    until(client, |s| {
        s.applied == expected && s.pending == 0 && s.connection == Connection::Connected
    })
    .await;
}

async fn recover(code: &str, path: &Path) -> Peer {
    let mut claim = Recovering::review(code).unwrap();
    claim.advance().await.unwrap();
    claim.advance().await.unwrap();
    let (profile, keys) = claim.finish().unwrap();
    let client = Client::start_borrowed(path, &profile, false).unwrap();
    client.enable_personal(&profile, Some(keys)).unwrap();
    client.set_online(true);
    until(&client, |s| s.connection == Connection::Connected).await;
    Peer { client, profile }
}

fn private(path: &Path, mode: u32) {
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        mode
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restore_all_streams_after_rotation_then_pair_again() -> Result<()> {
    let (origin, owner) = setup().await;
    let lost = owner.add(&origin).await;
    let old_account = owner.profile.binding.stream;
    let code = reserve(&owner).await;
    let (isolated, work_key) = owner.client.isolated_space_key(None)?;
    let (protected, secret_key) = Key::protect_space(old_account, SECRET)?;
    owner.client.edit(Command::Protect(isolated.clone()))?;
    owner.client.edit(Command::Protect(protected.clone()))?;
    let private_dir = tempdir()?;
    let vault = owner
        .child(
            &private_dir,
            child(&owner, &protected),
            &secret_key.encode(),
        )
        .await;
    let work = owner
        .child(&origin, child(&owner, &isolated), &work_key.encode())
        .await;
    work.edit(page())?;
    vault.edit(page())?;
    owner.client.edit(page())?;
    settle(&owner.client, 3).await;
    settle(&work, 1).await;
    settle(&vault, 1).await;
    owner
        .client
        .remove_device(lost.id(), Revision::default())
        .await
        .unwrap();
    for _ in 0..68 {
        owner.client.edit(page())?;
    }
    let tab = *owner
        .client
        .snapshot()
        .model
        .as_ref()
        .unwrap()
        .nodes
        .keys()
        .next()
        .unwrap();
    owner.client.edit(Command::close(tab))?;
    vault.edit(page())?;
    work.edit(page())?;
    settle(&owner.client, 72).await;
    settle(&vault, 2).await;
    settle(&work, 2).await;
    let backup = origin.path().join("archive.sqlite");
    let file = origin.path().join("relay.sqlite");
    Log::open(&file)?.backup(&backup)?;
    let original = fs::read(&backup)?;
    let host = tempdir()?;
    let target = host.path().join("restore");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("ws://{}/v1/live", listener.local_addr()?);
    let report = SpaceKeys::default().verify(&backup, &code, |id| {
        assert_eq!(
            id,
            SpaceLabel {
                id: protected.id,
                number: 1
            }
        );
        Ok(SECRET.to_string().into())
    })?;
    assert_eq!((report.entries, report.streams), (76, 3));
    assert_eq!(report.server, old_account.server);
    assert_eq!(fs::read(&backup)?, original);
    assert!(
        Log::open(&file)?
            .recognizes_recovery(&LinkCode::parse_recovery(&code).unwrap().ticket().permit)?
    );
    let mut asked = vec![];
    let result = SpaceKeys::default().restore(&backup, &target, &endpoint, &code, |id| {
        asked.push(id);
        Ok(SECRET.to_string().into())
    })?;
    assert_eq!(
        asked,
        [PasswordRequest::Existing(SpaceLabel {
            id: protected.id,
            number: 1
        })]
    );
    assert_eq!((result.entries, result.streams), (76, 3));
    assert_ne!(result.server, old_account.server);
    assert_eq!(fs::read(&backup)?, original);
    Log::verify_backup(&backup)?;
    let folder = target.join("relay");
    let new_file = folder.join("relay.sqlite");
    let new_code_file = target.join("recovery-code.txt");
    private(&target, 0o700);
    private(&folder, 0o700);
    private(&new_file, 0o600);
    private(&new_code_file, 0o600);
    private(&folder.join("endpoint"), 0o600);
    assert_eq!(fs::read_dir(&target)?.count(), 2);
    assert_eq!(fs::read_dir(&folder)?.count(), 2);
    let new_code = fs::read_to_string(&new_code_file)?;
    let new_setup = LinkCode::parse_recovery(&new_code).unwrap();
    let account = new_setup.stream;
    assert_eq!(new_setup.endpoint, endpoint);
    assert_eq!(account.server, result.server);
    assert_ne!(account.scope, old_account.scope);
    assert_ne!(account.epoch, old_account.epoch);
    let bytes = fs::read(&new_file)?;
    for item in [
        &code,
        &new_code,
        &owner.profile.token,
        &owner.profile.key,
        &secret_key.encode(),
        &work_key.encode(),
        &lost.profile.token,
        SECRET,
        "control.test",
        &owner.id().to_string(),
    ] {
        assert!(!bytes.windows(item.len()).any(|p| p == item.as_bytes()));
    }
    let restored = Log::open(&new_file)?;
    for old in [&owner, &lost] {
        assert!(
            restored
                .authenticate(&credential_digest(&old.profile.token))?
                .is_none()
        );
        assert!(restored.follow(old.id(), account, 0)?.is_err());
    }
    let old_setup = LinkCode::parse_recovery(&code).unwrap();
    assert!(!restored.recognizes_recovery(&old_setup.ticket().permit)?);
    let server =
        tokio::spawn(async move { axum::serve(listener, router(restored)).await.unwrap() });
    let device_dir = tempdir()?;
    let receiver = recover(&new_code, &device_dir.path().join("receiving")).await;
    settle(&receiver.client, 72).await;
    assert!(receiver.profile.key != owner.profile.key);
    let devices = receiver.client.devices().await.unwrap();
    assert_eq!(devices.devices.len(), 1);
    assert_eq!(devices.devices[0].id, receiver.id());
    assert_eq!(
        Recovering::review(&new_code).unwrap().advance().await,
        Err(DeviceError::RecoveryClosed)
    );
    let state = receiver.client.snapshot();
    let now = state.model.as_ref().unwrap();
    let mut expected = owner.client.snapshot().model.as_deref().unwrap().clone();
    assert_eq!(now.protected.len(), 2);
    for (old, new) in expected.protected.iter().zip(&now.protected) {
        assert_eq!((old.id, old.format), (new.id, new.format));
        assert_ne!(old.epoch, new.epoch);
        assert_ne!(old.salt, new.salt);
        assert_ne!(old.wrapped, new.wrapped);
    }
    expected.protected.clone_from(&now.protected);
    assert_eq!(&expected, now.as_ref());
    let (isolated2, key2) = receiver.client.isolated_space_key(Some(isolated.id))?;
    assert!(key2.encode() != work_key.encode());
    let work2 = receiver
        .child(&device_dir, child(&receiver, &isolated2), &key2.encode())
        .await;
    settle(&work2, 2).await;
    assert_eq!(work2.snapshot().model, work.snapshot().model);
    let protected2 = &now.protected[1];
    assert!(
        receiver
            .client
            .isolated_space_key(Some(protected2.id))
            .is_err()
    );
    assert!(Key::open_space(account, protected2, "the wrong password").is_err());
    let secret2 = Key::open_space(account, protected2, SECRET)?;
    assert!(secret_key.encode() != secret2.encode());
    let other_dir = tempdir()?;
    let vault2 = receiver
        .child(&other_dir, child(&receiver, protected2), &secret2.encode())
        .await;
    settle(&vault2, 2).await;
    assert_eq!(vault.snapshot().model, vault2.snapshot().model);
    let phone = receiver.add(&device_dir).await;
    settle(&phone.client, 72).await;
    phone.client.edit(page())?;
    settle(&receiver.client, 73).await;
    assert_eq!(
        phone.client.snapshot().model,
        receiver.client.snapshot().model
    );
    assert_eq!(owner.client.snapshot().applied, 72);
    server.abort();
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_never_publish_or_change_the_snapshot() -> Result<()> {
    let (source, peer) = setup().await;
    let active = reserve(&peer).await;
    let blocked = LinkCode::parse_recovery(&active).unwrap();
    let wrong = LinkCode::new(
        &blocked.endpoint,
        blocked.stream,
        blocked.permit(),
        Some(&Key::generate().encode()),
    )
    .unwrap()
    .encode_recovery()
    .unwrap();
    let (entry, _) = Key::protect_space(peer.profile.binding.stream, SECRET)?;
    peer.client.edit(page())?;
    peer.client.edit(Command::Protect(entry.clone()))?;
    settle(&peer.client, 2).await;
    let log = Log::open(&source.path().join("relay.sqlite"))?;
    let snapshot = source.path().join("no-child.sqlite");
    log.backup(&snapshot)?;
    let bytes = fs::read(&snapshot)?;
    let output = tempdir()?;
    let target = output.path().join("restored");
    let run = |code: &str, password: &str| {
        SpaceKeys::default().restore(&snapshot, &target, NEXT, code, |id| {
            assert_eq!(
                id,
                PasswordRequest::Existing(SpaceLabel {
                    id: entry.id,
                    number: 1
                })
            );
            Ok(password.to_owned().into())
        })
    };
    assert!(
        SpaceKeys::default()
            .verify(&snapshot, &wrong, |_| unreachable!())
            .is_err()
    );
    assert!(
        SpaceKeys::default()
            .verify(&snapshot, &active, |_| Ok(SECRET.to_string().into()))
            .is_err()
    );
    let bad_code = run(&wrong, SECRET).unwrap_err();
    assert!(bad_code.to_string().contains("recovery code"));
    let bad_password = run(&active, "this is a different secret").unwrap_err();
    assert!(bad_password.to_string().contains("Space password"));
    let incomplete = run(&active, SECRET).unwrap_err();
    assert!(
        incomplete
            .to_string()
            .contains("list of Spaces in the backup is incomplete")
    );
    assert_eq!(fs::read(&snapshot)?, bytes);
    assert_eq!(fs::read_dir(output.path())?.count(), 0);
    // A competing directory appearing mid-restore must also stay intact.
    let (other, second) = setup().await;
    let code = reserve(&second).await;
    let (secret, key) = Key::protect_space(second.profile.binding.stream, SECRET)?;
    second.client.edit(Command::Protect(secret.clone()))?;
    let c = second
        .child(&other, child(&second, &secret), &key.encode())
        .await;
    c.edit(page())?;
    settle(&c, 1).await;
    settle(&second.client, 1).await;
    let complete = other.path().join("complete.sqlite");
    Log::open(&other.path().join("relay.sqlite"))?.backup(&complete)?;
    assert!(
        SpaceKeys::default()
            .restore(&complete, &target, NEXT, &code, |_| {
                fs::create_dir(&target)?;
                fs::write(target.join("owner"), b"existing")?;
                Ok(SECRET.to_string().into())
            })
            .is_err()
    );
    assert_eq!(fs::read(target.join("owner"))?, b"existing");
    assert_eq!(fs::read_dir(&target)?.count(), 1);
    assert_eq!(fs::read_dir(output.path())?.count(), 1);
    assert!(
        SpaceKeys::default()
            .restore(&complete, &target, NEXT, &code, |_| unreachable!())
            .is_err()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recovery_rejects_an_unlisted_stream_or_damaged_content() -> Result<()> {
    let (source, peer) = setup().await;
    let code = reserve(&peer).await;
    peer.client.edit(page())?;
    settle(&peer.client, 1).await;
    let mut relay = Log::open(&source.path().join("relay.sqlite"))?;
    let file = source.path().join("bad-body.sqlite");
    relay.backup(&file)?;
    // The SQL structure passes even when the sealed content is damaged.
    {
        let copy = rusqlite::Connection::open(&file)?;
        let bytes: Vec<u8> =
            copy.query_row("SELECT envelope FROM log WHERE seq=1", [], |row| row.get(0))?;
        let mut item: mellow_wire::Envelope = serde_json::from_slice(&bytes)?;
        item.sealed = "a".repeat(80);
        copy.execute(
            "UPDATE log SET envelope=? WHERE seq=1",
            [serde_json::to_vec(&item)?],
        )?;
    }
    Log::verify_backup(&file)?;
    let output = tempdir()?;
    let target = output.path().join("restored");
    let checked = SpaceKeys::default()
        .verify(&file, &code, |_| unreachable!())
        .unwrap_err();
    assert!(checked.to_string().contains("authenticate edit"));
    let damaged = SpaceKeys::default()
        .restore(&file, &target, NEXT, &code, |_| unreachable!())
        .unwrap_err();
    assert!(damaged.to_string().contains("authenticate edit"));
    let dormant = Stream {
        server: relay.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    assert_eq!(
        relay.follow_space(peer.id(), peer.profile.binding.stream, dormant, 0, true)?,
        Ok(0)
    );
    let extra = source.path().join("orphaned.sqlite");
    relay.backup(&extra)?;
    assert!(
        SpaceKeys::default()
            .verify(&extra, &code, |_| unreachable!())
            .is_err()
    );
    assert!(
        SpaceKeys::default()
            .restore(&extra, &target, NEXT, &code, |_| unreachable!())
            .is_err()
    );
    assert_eq!(fs::read_dir(output.path())?.count(), 0);
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn migrate_between_proxy_and_direct_transport_via_a_fresh_relay() -> Result<()> {
    use mellow_relay::{installation::DirectRelay, serve_direct};
    use mellow_wire::link::Transport;

    let (origin, owner) = setup().await;
    owner.client.edit(page())?;
    settle(&owner.client, 1).await;
    let code = reserve(&owner).await;
    let backup = origin.path().join("proxy.sqlite");
    Log::open(&origin.path().join("relay.sqlite"))?.backup(&backup)?;
    let dir = tempdir()?;
    let target = dir.path().join("new");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let host = listener.local_addr()?.to_string();
    assert!(
        SpaceKeys::default()
            .restore_direct(&backup, &target, "https://bad", &code, |_| unreachable!())
            .is_err()
    );
    assert!(!target.exists());

    SpaceKeys::default().restore_direct(&backup, &target, &host, &code, |_| unreachable!())?;
    let files = target.join("relay");
    private(&files.join("relay.key"), 0o600);
    let next = fs::read_to_string(target.join("recovery-code.txt"))?;
    let direct = DirectRelay::open(&files)?;
    assert_eq!(
        LinkCode::parse_recovery(&next).unwrap().transport(),
        Transport::Direct(direct.identity.fingerprint())
    );
    let server = tokio::spawn(serve_direct(listener, direct.log, direct.identity));
    let receiver = recover(&next, &dir.path().join("direct-device")).await;
    settle(&receiver.client, 1).await;
    assert!(receiver.profile.token.starts_with("ml65:"));
    receiver.client.edit(page())?;
    settle(&receiver.client, 2).await;
    let code = reserve(&receiver).await;
    let archive = dir.path().join("direct.sqlite");
    Log::open(&files.join("relay.sqlite"))?.backup(&archive)?;
    let secret = fs::read(files.join("relay.key"))?;
    assert!(
        !fs::read(&archive)?
            .windows(secret.len())
            .any(|s| s == secret)
    );
    server.abort();

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("ws://{}/v1/live", listener.local_addr()?);
    let target = dir.path().join("return");
    assert!(
        SpaceKeys::default()
            .restore(
                &archive,
                &target,
                &direct.endpoint,
                &code,
                |_| unreachable!()
            )
            .is_err()
    );
    assert!(!target.exists());
    SpaceKeys::default().restore(&archive, &target, &endpoint, &code, |_| unreachable!())?;
    let log = Log::open(&target.join("relay/relay.sqlite"))?;
    assert_eq!(log.transport()?, Transport::Proxy);
    assert!(!target.join("relay/relay.key").exists());
    let server = tokio::spawn(async move { axum::serve(listener, router(log)).await.unwrap() });
    let next = fs::read_to_string(target.join("recovery-code.txt"))?;
    let final_device = recover(&next, &dir.path().join("proxy-device")).await;
    settle(&final_device.client, 2).await;
    assert!(mellow_wire::link::valid_bearer(&final_device.profile.token));
    assert_ne!(
        receiver.profile.binding.stream.server,
        final_device.profile.binding.stream.server
    );
    assert_eq!(
        receiver.client.snapshot().model,
        final_device.client.snapshot().model
    );
    server.abort();
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_space_keys_are_separate_from_one_another_and_the_recovery_code() -> Result<()> {
    let (source, peer) = setup().await;
    let code = reserve(&peer).await;
    let account = peer.profile.binding.stream;
    let (first, key) = Key::protect_space(account, SECRET)?;
    let (isolated, work) = peer.client.isolated_space_key(None)?;
    let (last, other) = Key::protect_space(account, SECRET)?;
    let root = tempdir()?;
    let mut profiles = vec![];
    let mut dirs = vec![];
    for (entry, key) in [(&first, &key), (&isolated, &work), (&last, &other)] {
        peer.client.edit(Command::Protect(entry.clone()))?;
        let dir = tempdir()?;
        let profile = peer.child(&dir, child(&peer, entry), &key.encode()).await;
        profile.edit(page())?;
        settle(&profile, 1).await;
        profiles.push(profile);
        dirs.push(dir);
    }
    settle(&peer.client, 3).await;
    let log = Log::open(&source.path().join("relay.sqlite"))?;
    let snapshot = root.path().join("backup.sqlite");
    log.backup(&snapshot)?;
    let bytes = fs::read(&snapshot)?;
    let file = root.path().join("key");
    let password = |_: SpaceLabel| Ok(SECRET.to_string().into());
    assert!(save_space_key(&snapshot, &code, 0, &file, |_| unreachable!()).is_err());
    assert!(save_space_key(&snapshot, &code, 3, &file, |_| unreachable!()).is_err());
    assert!(
        save_space_key(&snapshot, &code, 2, &file, |_| Ok("An incorrect password"
            .to_string()
            .into()))
        .is_err()
    );
    assert!(!file.exists());
    save_space_key(&snapshot, &code, 2, &file, |id| {
        assert_eq!(
            id,
            SpaceLabel {
                id: last.id,
                number: 2
            }
        );
        password(id)
    })?;
    private(&file, 0o600);
    let sealed = fs::read_to_string(&file)?;
    for item in [
        SECRET,
        &other.encode(),
        &peer.profile.key,
        &code,
        &last.id.to_string(),
        "control.test",
    ] {
        assert!(!sealed.contains(item));
    }
    assert!(save_space_key(&snapshot, &code, 2, &file, |_| unreachable!()).is_err());
    assert_eq!(fs::read_to_string(&file)?, sealed);
    assert_eq!(fs::read(&snapshot)?, bytes);
    profiles[2].edit(page())?;
    settle(&profiles[2], 2).await;
    let later = root.path().join("later.sqlite");
    log.backup(&later)?;
    let mut keys = SpaceKeys::default();
    keys.add(&file)?;
    assert!(keys.add(&file).is_err());
    let mut asked = vec![];
    let report = keys.verify(&later, &code, |id| {
        asked.push(id);
        password(id)
    })?;
    assert_eq!(
        asked,
        [SpaceLabel {
            id: first.id,
            number: 1
        }]
    );
    assert_eq!((report.streams, report.entries), (4, 7));
    let before = root.path().join("other-key");
    save_space_key(&later, &code, 1, &before, password)?;
    let mut keys = SpaceKeys::default();
    keys.add(&file)?;
    keys.add(&before)?;
    keys.verify(&snapshot, &code, |_| unreachable!())?;

    // Renumbering the second key cannot recover the first Space, even
    // when the same password was used to protect both.
    fs::write(&file, sealed.replacen(":2:", ":1:", 1))?;
    let mut wrong = SpaceKeys::default();
    wrong.add(&file)?;
    assert!(wrong.verify(&snapshot, &code, |_| unreachable!()).is_err());
    fs::write(&file, sealed.replacen(":2:", ":3:", 1))?;
    let mut unused = SpaceKeys::default();
    unused.add(&file)?;
    assert!(unused.verify(&snapshot, &code, password).is_err());
    let planted = root.path().join("link");
    std::os::unix::fs::symlink(&file, &planted)?;
    assert!(SpaceKeys::default().add(&planted).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    assert!(SpaceKeys::default().add(&file).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    fs::write(
        &file,
        format!("mellow-space-backup-v1:1:{}\n", "a".repeat(600)),
    )?;
    assert!(SpaceKeys::default().add(&file).is_err());
    assert_eq!(fs::read(&snapshot)?, bytes);
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn using_a_space_key_requires_a_password_on_the_new_relay() -> Result<()> {
    const NEW: &str = "The new gate at the south station";
    let (source, peer) = setup().await;
    let code = reserve(&peer).await;
    let (entry, key) = Key::protect_space(peer.profile.binding.stream, SECRET)?;
    peer.client.edit(Command::Protect(entry.clone()))?;
    let room = peer
        .child(&source, child(&peer, &entry), &key.encode())
        .await;
    room.edit(page())?;
    settle(&room, 1).await;
    settle(&peer.client, 1).await;
    let log = Log::open(&source.path().join("relay.sqlite"))?;
    let root = tempdir()?;
    let file = root.path().join("key");
    let snapshot = root.path().join("before.sqlite");
    log.backup(&snapshot)?;
    let bytes = fs::read(&snapshot)?;
    save_space_key(&snapshot, &code, 1, &file, |_| {
        Ok(SECRET.to_string().into())
    })?;
    let read = || -> Result<SpaceKeys> {
        let mut keys = SpaceKeys::default();
        keys.add(&file)?;
        Ok(keys)
    };
    let target = root.path().join("restored");
    let issue = |secret: &str| {
        read()?.restore(&snapshot, &target, NEXT, &code, |request| {
            assert_eq!(request, PasswordRequest::New(1));
            Ok(secret.to_string().into())
        })
    };
    assert!(issue("short").is_err());
    assert!(!target.exists());
    let rebuilt = issue(NEW)?;
    assert_eq!((rebuilt.entries, rebuilt.streams), (2, 2));
    let new_file = target.join("relay/relay.sqlite");
    let new_code = fs::read_to_string(target.join("recovery-code.txt"))?;
    assert!(
        read()?
            .verify(&new_file, &new_code, |_| unreachable!())
            .is_err()
    );
    assert!(
        SpaceKeys::default()
            .verify(&new_file, &new_code, |_| Ok(SECRET.to_string().into()))
            .is_err()
    );
    let checked = SpaceKeys::default().verify(&new_file, &new_code, |id| {
        assert_eq!(
            id,
            SpaceLabel {
                id: entry.id,
                number: 1
            }
        );
        Ok(NEW.to_string().into())
    })?;
    assert_eq!(checked.server, rebuilt.server);
    assert_eq!(fs::read(&snapshot)?, bytes);
    assert_eq!(fs::read_dir(target.join("relay"))?.count(), 2);
    let sealed = fs::read_to_string(&file)?;
    let contents = fs::read(&new_file)?;
    for item in [SECRET, NEW, &key.encode(), sealed.trim()] {
        assert!(!contents.windows(item.len()).any(|p| p == item.as_bytes()));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restore_reseals_ordinary_visits_with_their_titles_and_clear_boundary() -> Result<()> {
    use super::visits::matching;
    use mellow_sync::VisitQuery;
    let (origin, owner) = setup().await;
    let lost = owner.add(&origin).await;
    let code = reserve(&owner).await;
    let client = &owner.client;
    client.enable_visit_sync(&owner.profile)?;
    let url = "https://orchard.example/elm";
    let old = client.record_visit(url.into(), "Old trip".into())?;
    matching(client, &[old]).await;
    client.clear_visits(2..=3)?;
    matching(client, &[]).await;
    let first = client.record_visit(url.into(), "January".into())?;
    matching(client, &[first]).await;
    client
        .remove_device(lost.id(), Revision::default())
        .await
        .unwrap();
    let last = client.record_visit(url.into(), "February".into())?;
    matching(client, &[last, first]).await;
    client.retitle_visit(last, "April".into())?;
    matching(client, &[last, first]).await;
    client.edit(page())?;
    settle(client, 1).await;
    let query = VisitQuery::new("");
    let expected = client.visits(&query, None, 100, false)?;
    assert_eq!(expected[0].title, "April");
    let archive = origin.path().join("export.sqlite");
    Log::open(&origin.path().join("relay.sqlite"))?.backup(&archive)?;
    let host = tempdir()?;
    let target = host.path().join("restore");
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("ws://{}/v1/live", listener.local_addr()?);
    let source = SpaceKeys::default().verify(&archive, &code, |_| unreachable!())?;
    assert_eq!((source.entries, source.streams), (6, 2));
    let report =
        SpaceKeys::default().restore(&archive, &target, &endpoint, &code, |_| unreachable!())?;
    assert_eq!((report.entries, report.streams), (6, 2));
    let file = target.join("relay/relay.sqlite");
    for path in [&archive, &file] {
        let bytes = fs::read(path)?;
        for word in [url, "Old trip", "January", "February", "April"] {
            assert!(!bytes.windows(word.len()).any(|p| p == word.as_bytes()));
        }
    }
    let code = fs::read_to_string(target.join("recovery-code.txt"))?;
    let relay = Log::open(&file)?;
    let server = tokio::spawn(async move { axum::serve(listener, router(relay)).await.unwrap() });
    let restored = recover(&code, &host.path().join("restored-client")).await;
    settle(&restored.client, 1).await;
    restored.client.enable_visit_sync(&restored.profile)?;
    matching(&restored.client, &[last, first]).await;
    assert_eq!(restored.client.visits(&query, None, 100, false)?, expected);
    let extra = restored.client.record_visit(url.into(), "June".into())?;
    matching(&restored.client, &[extra, last, first]).await;
    let peer = restored.add(&host).await;
    peer.client.enable_visit_sync(&peer.profile)?;
    matching(&peer.client, &[extra, last, first]).await;
    server.abort();
    Ok(())
}
