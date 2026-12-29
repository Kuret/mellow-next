use super::*;
use mellow_relay::{
    installation::{DirectRelay, DirectService, provision_direct, renew},
    serve_direct_until,
};
use mellow_wire::link::{ServerChange, Transport};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};
use tokio::task::JoinHandle;

fn start(dir: &Path, listener: TcpListener) -> JoinHandle<()> {
    let service = DirectService::lock(dir).unwrap();
    tokio::spawn(async move {
        loop {
            let relay = service.load().unwrap();
            serve_direct_until(
                &listener,
                relay.log,
                relay.identity,
                service.wait_for_change(),
            )
            .await
            .unwrap();
        }
    })
}

async fn first() -> (TempDir, Peer, JoinHandle<()>) {
    let dir = tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = provision_direct(dir.path(), &socket.local_addr().unwrap().to_string()).unwrap();
    let mut relay = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let setup = relay.first_device(&endpoint, false).unwrap();
    let task = start(dir.path(), socket);
    let mut joining = Joining::new(&setup.encode()).unwrap();
    joining.advance().await.unwrap();
    joining.advance().await.unwrap();
    let owner = Peer::start(&dir, &joining).await;
    (dir, owner, task)
}

fn change(relay: &DirectRelay) -> ServerChange {
    relay.log.server_change(&relay.endpoint, None).unwrap()
}

fn child(peer: &Peer) -> Stream {
    Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..peer.profile.binding.stream
    }
}

async fn paused(client: &Client) {
    until(client, |s| {
        s.connection == Connection::Paused(Stop::WrongStream)
    })
    .await;
}

async fn current(client: &Client, seq: u64) {
    until(client, |s| {
        s.pending == 0 && s.applied == seq && s.connection == Connection::Connected
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn offline_edits_and_locked_receivers_follow_a_confirmed_server_key() {
    let (dir, owner, server) = first().await;
    let phone = owner.add(&dir).await;
    let lost = owner.add(&dir).await;
    let scope = child(&owner);
    let key = Key::generate().encode();
    let a = owner.child(&dir, scope, &key).await;
    let b = phone.child(&dir, scope, &key).await;
    owner.client.edit(page()).unwrap();
    a.edit(page()).unwrap();
    current(&phone.client, 1).await;
    current(&b, 1).await;
    // A receiving peer may paint before the writer gets its own echo.
    // Start the one-offline-edit case with both writers caught up too.
    current(&owner.client, 1).await;
    current(&a, 1).await;
    b.lock().unwrap();
    owner.client.set_online(false);
    a.set_online(false);
    until(&a, |s| s.connection == Connection::Offline).await;
    until(&owner.client, |s| s.connection == Connection::Offline).await;
    owner.client.edit(page()).unwrap();
    a.edit(page()).unwrap();
    phone
        .client
        .remove_device(lost.id(), Revision::default())
        .await
        .unwrap();
    let relay = renew(dir.path(), None).await.unwrap();
    let code = change(&relay);
    paused(&phone.client).await;
    assert_eq!(
        owner.client.confirm_server(&code).await,
        Err(DeviceError::Offline)
    );
    assert_eq!(
        lost.client.confirm_server(&code).await,
        Err(DeviceError::Closed)
    );
    assert_eq!(
        phone.client.server_destination(&code),
        Some(relay.endpoint.clone())
    );
    assert_eq!(
        phone.client.personal_endpoint().as_ref(),
        Some(&phone.profile.endpoint)
    );
    assert!(b.server_destination(&code).is_none());
    phone.client.confirm_server(&code).await.unwrap();
    current(&phone.client, 1).await;
    assert!(phone.client.server_destination(&code).is_none());
    owner.client.set_online(true);
    a.set_online(true);
    paused(&owner.client).await;
    assert_eq!(a.snapshot().pending, 1);
    assert_eq!(owner.client.snapshot().pending, 1);
    owner.client.confirm_server(&code).await.unwrap();
    current(&owner.client, 2).await;
    current(&a, 2).await;
    current(&phone.client, 2).await;
    until(&b, |s| s.received == 2 && s.model.is_none()).await;
    b.unlock(Key::decode(&key).unwrap()).unwrap();
    current(&b, 2).await;
    assert_eq!(owner.client.devices().await.unwrap().revision.number, 1);
    let fresh = renew(dir.path(), None).await.unwrap();
    let latest = change(&fresh);
    paused(&owner.client).await;
    owner.client.confirm_server(&latest).await.unwrap();
    current(&owner.client, 2).await;
    let Transport::Direct(pin) = Transport::parse(&fresh.endpoint).unwrap() else {
        panic!()
    };
    let rollback =
        ServerChange::new(owner.profile.binding.stream, pin, &owner.profile.endpoint).unwrap();
    assert!(owner.client.server_destination(&rollback).is_none());
    let path = dir.path().join(owner.id().to_string());
    drop(a);
    drop(owner.client);
    let again = Client::start_borrowed(&path, &owner.profile, false).unwrap();
    again.enable_personal(&owner.profile, None).unwrap();
    assert_eq!(again.personal_endpoint(), Some(fresh.endpoint));
    again.set_online(true);
    current(&again, 2).await;
    assert!(again.server_destination(&rollback).is_none());
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_server_missing_only_a_locked_edit_cannot_replace_the_pin() {
    let (dir, owner, server) = first().await;
    let hidden = owner
        .child(&dir, child(&owner), &Key::generate().encode())
        .await;
    owner.client.edit(page()).unwrap();
    current(&owner.client, 1).await;
    hidden.edit(page()).unwrap();
    current(&hidden, 1).await;
    let prior = tempdir().unwrap();
    fs::set_permissions(prior.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let db = prior.path().join("relay.sqlite");
    DirectRelay::open(dir.path())
        .unwrap()
        .log
        .backup(&db)
        .unwrap();
    for file in ["relay.key", "endpoint"] {
        fs::copy(dir.path().join(file), prior.path().join(file)).unwrap();
    }
    hidden.edit(page()).unwrap();
    current(&hidden, 2).await;
    hidden.lock().unwrap();
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let copy = renew(
        prior.path(),
        Some(&socket.local_addr().unwrap().to_string()),
    )
    .await
    .unwrap();
    let old = start(prior.path(), socket);
    let code = change(&copy);
    assert_eq!(
        owner.client.confirm_server(&code).await,
        Err(DeviceError::Changed)
    );
    assert_eq!(
        owner.client.personal_endpoint(),
        Some(owner.profile.endpoint.clone())
    );
    owner.client.edit(page()).unwrap();
    current(&owner.client, 2).await;
    assert_eq!(
        copy.log
            .follow(owner.id(), owner.profile.binding.stream, 0)
            .unwrap(),
        Ok(1)
    );
    old.abort();
    server.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancellation_or_a_failed_local_commit_keeps_the_old_identity() {
    let (dir, owner, server) = first().await;
    let original = &owner.profile.endpoint;
    let Transport::Direct(pin) = Transport::parse(original).unwrap() else {
        panic!()
    };
    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let candidate =
        Transport::direct_endpoint(&dead.local_addr().unwrap().to_string(), [55; 32]).unwrap();
    let proposal = ServerChange::new(owner.profile.binding.stream, pin, &candidate).unwrap();
    // Reviewing a code must not put anything on the wire.
    assert_eq!(owner.client.server_destination(&proposal), Some(candidate));
    assert!(
        timeout(Duration::from_millis(100), dead.accept())
            .await
            .is_err()
    );
    {
        let request = owner.client.confirm_server(&proposal);
        tokio::pin!(request);
        let _hold = tokio::select! {
            result= &mut request=>panic!("Unexpected reply {result:?}"),
            result=timeout(Duration::from_secs(2),dead.accept())=>result.unwrap().unwrap(),
        };
        assert_eq!(
            owner.client.confirm_server(&proposal).await,
            Err(DeviceError::Changed)
        );
    }
    assert_eq!(owner.client.personal_endpoint().as_ref(), Some(original));
    owner.client.edit(page()).unwrap();
    current(&owner.client, 1).await;

    let relay = renew(dir.path(), None).await.unwrap();
    let code = change(&relay);
    paused(&owner.client).await;
    let path = dir.path().join(owner.id().to_string());
    let disk = rusqlite::Connection::open(&path).unwrap();
    disk.execute_batch(
        "CREATE TRIGGER full BEFORE INSERT ON local_state WHEN NEW.slot=41
                    BEGIN SELECT raise(ABORT,'disk full'); END;",
    )
    .unwrap();
    assert_eq!(
        owner.client.confirm_server(&code).await,
        Err(DeviceError::Storage)
    );
    assert_eq!(owner.client.personal_endpoint().as_ref(), Some(original));
    owner.client.edit(page()).unwrap();
    assert_eq!(owner.client.snapshot().pending, 1);
    disk.execute_batch("DROP TRIGGER full;").unwrap();
    owner.client.confirm_server(&code).await.unwrap();
    current(&owner.client, 2).await;
    assert_eq!(owner.client.personal_endpoint(), Some(relay.endpoint));
    assert_eq!(
        owner.client.confirm_server(&code).await,
        Err(DeviceError::Invalid)
    );
    server.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_recovery_code_can_finish_across_two_relay_replacements() {
    use mellow_sync::devices::{Backup, Recovering};
    let (dir, owner, server) = first().await;
    owner.client.edit(page()).unwrap();
    current(&owner.client, 1).await;
    let mut backup = Backup::new(&owner.client).unwrap();
    backup.reserve(&owner.client, &owner.profile).await.unwrap();
    let code = backup.code().unwrap();
    let one = renew(dir.path(), None).await.unwrap();
    let initial = change(&one);
    let mut incoming = Recovering::review(code).unwrap();
    assert_eq!(
        incoming.server_destination(&initial),
        Some(one.endpoint.clone())
    );
    assert_eq!(incoming.endpoint().unwrap(), owner.profile.endpoint);
    incoming.confirm_server(&initial).unwrap();
    incoming.advance().await.unwrap();
    assert!(!incoming.can_cancel());
    let mut resumed = restored(&incoming);
    let two = renew(dir.path(), None).await.unwrap();
    assert!(resumed.confirm_server(&initial).is_err());
    resumed.confirm_server(&change(&two)).unwrap();
    let mut activation = restored(&resumed);
    activation.advance().await.unwrap();
    assert!(activation.complete());
    let (profile, keys) = activation.finish().unwrap();
    assert_eq!(profile.endpoint, two.endpoint);
    assert!(profile.key == owner.profile.key);
    let joined = Client::start_borrowed(&dir.path().join("joined"), &profile, false).unwrap();
    joined.enable_personal(&profile, Some(keys)).unwrap();
    joined.set_online(true);
    current(&joined, 1).await;
    // The operator can supply the replacement for a code which missed
    // both changes, but spending a one-use code still retires it.
    let mut replay = Recovering::review(code).unwrap();
    let old_id = initial.previous_id();
    let skip = two.log.server_change(&two.endpoint, Some(&old_id)).unwrap();
    replay.confirm_server(&skip).unwrap();
    assert_eq!(replay.advance().await, Err(DeviceError::RecoveryClosed));
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replaying_the_last_activation_receipt_does_not_restore_cancelled_invites() {
    let (dir, owner, server) = first().await;
    let (_, mut ready) = owner.invite().await;
    let mut retry = restored(&ready);
    ready.advance().await.unwrap();
    let (_, mut unclaimed) = owner.invite().await;
    let new = renew(dir.path(), None).await.unwrap();
    let code = change(&new);
    retry.confirm_server(&code).unwrap();
    let mut retry = restored(&retry);
    retry.advance().await.unwrap();
    let profile = retry.finish().unwrap();
    assert_eq!(profile.endpoint, new.endpoint);
    assert_eq!(profile.binding, ready.finish().unwrap().binding);
    assert!(profile.token == ready.finish().unwrap().token);
    let joined = Peer::start(&dir, &retry).await;
    assert_eq!(joined.client.devices().await.unwrap().devices.len(), 2);
    unclaimed.confirm_server(&code).unwrap();
    assert_eq!(
        unclaimed.advance().await,
        Err(mellow_sync::link::Error::Closed)
    );
    unclaimed.cancel().await.unwrap();
    assert!(unclaimed.finish().is_err());
    server.abort();
}
