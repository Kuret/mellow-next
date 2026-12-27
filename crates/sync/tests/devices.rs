//! Real sockets and separate SQLite files. No trial provisioning.
use mellow_model::{Command, HOME, Id, Placement};
use mellow_relay::{Log, router};
use mellow_sync::{
    Client, Connection, Key, Profile, Snapshot,
    devices::DeviceError,
    link::{Inviting, Joining},
};
use mellow_wire::{Stop, Stream, devices::Revision};
use std::time::Duration;
use tempfile::{TempDir, tempdir};
use tokio::{net::TcpListener, time::timeout};

async fn until(client: &Client, test: impl Fn(&Snapshot) -> bool) {
    let mut changes = client.subscribe();
    timeout(Duration::from_secs(12), changes.wait_for(|s| test(s)))
        .await
        .unwrap_or_else(|_| {
            let now = client.snapshot();
            panic!(
                "Timed out at {:?}, {} applied, {} pending",
                now.connection, now.applied, now.pending
            );
        })
        .unwrap();
}

fn page() -> Command {
    Command::Open {
        id: Id::new_v4(),
        at: Placement::end(HOME),
        title: "Control".into(),
        url: "https://control.test/".into(),
    }
}

struct Peer {
    client: Client,
    profile: Profile,
}

impl Peer {
    async fn start(dir: &TempDir, joining: &Joining) -> Self {
        let profile = joining.finish().unwrap();
        let db = dir.path().join(profile.binding.device.to_string());
        let client = Client::start_borrowed(&db, &profile, false).unwrap();
        client
            .enable_personal(&profile, Some(joining.history().unwrap()))
            .unwrap();
        client.set_online(true);
        until(&client, |s| s.connection == Connection::Connected).await;
        Self { client, profile }
    }

    fn id(&self) -> Id {
        self.profile.binding.device
    }

    async fn invite(&self) -> (Inviting, Joining) {
        let mut invite = Inviting::new(&self.profile).unwrap();
        invite.advance(&self.profile).await.unwrap();
        let mut next = Joining::new(invite.share().unwrap()).unwrap();
        next.advance().await.unwrap();
        invite.advance(&self.profile).await.unwrap();
        let grant = self.client.approval_keys().await.unwrap();
        invite
            .approve_with_history(&self.profile, next.digits().unwrap(), &grant)
            .await
            .unwrap();
        next.advance().await.unwrap();
        // Simulate process death at the last durable step before activation.
        let restored = serde_json::from_slice(&serde_json::to_vec(&next).unwrap()).unwrap();
        (invite, restored)
    }

    async fn add(&self, dir: &TempDir) -> Self {
        let (mut invite, mut next) = self.invite().await;
        next.advance().await.unwrap();
        invite.advance(&self.profile).await.unwrap();
        Self::start(dir, &next).await
    }

    async fn child(&self, dir: &TempDir, stream: Stream, key: &str) -> Client {
        let path = dir.path().join(format!("child-{}", self.id()));
        let child = Client::start_space(
            &path,
            self.profile.credential(),
            stream,
            Key::decode(key).unwrap(),
            false,
        )
        .unwrap();
        child.inherit_delivery(&self.client).unwrap();
        child.set_online(true);
        until(&child, |s| s.connection == Connection::Connected).await;
        child
    }
}

async fn setup() -> (TempDir, Peer) {
    let dir = tempdir().unwrap();
    let mut relay = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let code = relay.first_device(&endpoint, false).unwrap();
    tokio::spawn(async move { axum::serve(listener, router(relay)).await.unwrap() });
    let mut joining = Joining::new(&code.encode()).unwrap();
    joining.advance().await.unwrap();
    joining.advance().await.unwrap();
    let first = Peer::start(&dir, &joining).await;
    (dir, first)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_edits_rejoin_after_two_removals_without_reusing_an_old_key() {
    let (dir, owner) = setup().await;
    let phone = owner.add(&dir).await;
    let lost = phone.add(&dir).await;
    let (mut interrupted, mut applicant) = owner.invite().await;
    let zero = Revision::default();
    let a = &owner.client;
    let b = &phone.client;
    let c = &lost.client;
    let listing = a.devices().await.unwrap();
    assert_eq!(listing.revision, zero);
    assert_eq!(listing.devices.len(), 3);
    assert!(
        listing
            .devices
            .iter()
            .all(|d| d.platform.is_some() && d.here == (d.id == owner.id()))
    );
    assert_eq!(
        a.remove_device(owner.id(), zero).await,
        Err(DeviceError::Invalid)
    );
    a.edit(page()).unwrap();
    until(b, |s| s.applied == 1).await;
    until(c, |s| s.applied == 1).await;
    b.set_online(false);
    until(b, |s| s.connection == Connection::Offline).await;
    for _ in 0..53 {
        b.edit(page()).unwrap();
    }
    assert_eq!(b.devices().await.unwrap_err(), DeviceError::Offline);
    let first = a.remove_device(lost.id(), zero).await.unwrap();
    assert_eq!(first.number, 1);
    assert!(applicant.advance().await.is_err());
    assert!(interrupted.advance(&owner.profile).await.is_err());
    until(c, |s| s.connection == Connection::Paused(Stop::Access)).await;
    assert_eq!(c.devices().await.unwrap_err(), DeviceError::Closed);
    c.edit(page()).unwrap();
    a.edit(page()).unwrap();
    until(a, |s| s.applied == 2).await;
    // A brand new client was never a recipient in the first handoff.
    let later = owner.add(&dir).await;
    until(&later.client, |s| s.applied == 2).await;
    assert_eq!(later.client.snapshot().model, a.snapshot().model);
    later.client.edit(page()).unwrap();
    until(a, |s| s.applied == 3).await;
    assert_eq!(
        a.remove_device(later.id(), zero).await,
        Err(DeviceError::Changed)
    );
    let second = a.remove_device(later.id(), first).await.unwrap();
    assert_eq!(second.number, 2);
    a.edit(page()).unwrap();
    until(a, |s| s.applied == 4).await;
    b.set_online(true);
    until(b, |s| s.applied == 57 && s.pending == 0).await;
    until(a, |s| s.applied == 57).await;
    assert_eq!(a.snapshot().model, b.snapshot().model);
    assert_eq!(c.snapshot().applied, 1);
    assert_eq!(c.snapshot().pending, 1);
    let relay = Log::open(&dir.path().join("relay.sqlite")).unwrap();
    let stream = owner.profile.binding.stream;
    let data = relay.read(phone.id(), stream, 0, 57).unwrap().unwrap();
    assert_eq!(data.len(), 57);
    for row in data {
        let expected = match row.seq {
            1 => zero,
            2 | 3 => first,
            _ => second,
        };
        assert_eq!(Revision::split(&row.envelope.sealed).unwrap().0, expected);
    }
    assert_eq!(
        relay.follow(lost.id(), stream, 0).unwrap(),
        Err(Stop::Access)
    );
    // Reopen without a grant. This must use the original card and saved history.
    let path = dir.path().join(phone.id().to_string());
    drop(phone.client);
    let again = Client::start_borrowed(&path, &phone.profile, false).unwrap();
    again.enable_personal(&phone.profile, None).unwrap();
    again.set_online(true);
    until(&again, |s| s.connection == Connection::Connected).await;
    assert_eq!(again.devices().await.unwrap().revision, second);
    again.edit(page()).unwrap();
    until(a, |s| s.applied == 58).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_keys_stay_locked_across_revocation_and_cli_exclusions() {
    let (dir, owner) = setup().await;
    let receiver = owner.add(&dir).await;
    let lost = owner.add(&dir).await;
    let (_, mut reserved) = owner.invite().await;
    reserved.advance().await.unwrap();
    let missing = reserved.finish().unwrap();
    let zero = Revision::default();
    assert_eq!(
        owner.client.remove_device(lost.id(), zero).await,
        Err(DeviceError::MissingCard)
    );
    let relay = Log::open(&dir.path().join("relay.sqlite")).unwrap();
    relay.revoke(missing.binding.device).unwrap();
    let scope = Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..owner.profile.binding.stream
    };
    let password_key = Key::generate().encode();
    let x = owner.child(&dir, scope, &password_key).await;
    let y = receiver.child(&dir, scope, &password_key).await;
    let z = lost.child(&dir, scope, &password_key).await;
    assert_eq!(x.devices().await.unwrap_err(), DeviceError::Closed);
    receiver.client.lock().unwrap();
    y.lock().unwrap();
    assert_eq!(
        receiver.client.devices().await.unwrap_err(),
        DeviceError::Closed
    );
    let now = owner.client.remove_device(lost.id(), zero).await.unwrap();
    assert_eq!(owner.client.devices().await.unwrap().devices.len(), 2);
    x.edit(page()).unwrap();
    owner.client.edit(page()).unwrap();
    until(&y, |s| s.received == 1).await;
    until(&receiver.client, |s| s.received == 1).await;
    until(&z, |s| s.connection == Connection::Paused(Stop::Access)).await;
    for client in [&receiver.client, &y] {
        assert!(client.snapshot().model.is_none());
        assert_eq!(client.snapshot().applied, 0);
    }
    receiver
        .client
        .unlock(Key::decode(&receiver.profile.key).unwrap())
        .unwrap();
    assert_eq!(receiver.client.devices().await.unwrap().revision, now);
    assert!(
        y.unlock(Key::decode(&receiver.profile.key).unwrap())
            .is_err()
    );
    y.unlock(Key::decode(&password_key).unwrap()).unwrap();
    assert_eq!(x.snapshot().model, y.snapshot().model);
    assert_eq!(z.snapshot().received, 0);
    let record = relay
        .read(receiver.id(), scope, 0, 1)
        .unwrap()
        .unwrap()
        .remove(0);
    assert_eq!(Revision::split(&record.envelope.sealed).unwrap().0, now);
    let ordinary = owner.profile.binding.stream;
    assert_eq!(
        relay.follow(missing.binding.device, ordinary, 0).unwrap(),
        Err(Stop::Access)
    );
}
