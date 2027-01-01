//! Real sockets and separate SQLite files. No trial provisioning.
#[cfg(target_os = "linux")]
#[path = "devices/change.rs"]
mod change;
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
fn restored<T: serde::Serialize + serde::de::DeserializeOwned>(state: &T) -> T {
    let bytes = zeroize::Zeroizing::new(serde_json::to_vec(state).unwrap());
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recovery_rejoins_after_losing_every_installation_even_across_key_changes() {
    use mellow_sync::devices::{Backup, Recovering};
    use mellow_wire::link::LinkCode;
    let (dir, owner) = setup().await;
    let phone = owner.add(&dir).await;
    let survivor = owner.add(&dir).await;
    let mut backup = Backup::new(&owner.client).unwrap();
    assert!(backup.code().is_none());
    // Power loss on the issuer after the relay commits.
    restored(&backup)
        .reserve(&owner.client, &owner.profile)
        .await
        .unwrap();
    backup.reserve(&owner.client, &owner.profile).await.unwrap();
    let code = backup.code().unwrap();
    assert!(code.starts_with("mellow-recovery-v1:"));
    assert!(Joining::new(code).is_err());
    let mut duplicate = Backup::new(&survivor.client).unwrap();
    assert_eq!(
        duplicate.reserve(&survivor.client, &survivor.profile).await,
        Err(DeviceError::Reserved)
    );
    owner.client.edit(page()).unwrap();
    until(&survivor.client, |s| s.applied == 1).await;
    let first = phone
        .client
        .remove_device(owner.id(), Revision::default())
        .await
        .unwrap();
    survivor.client.edit(page()).unwrap();
    until(&phone.client, |s| s.applied == 2).await;
    let second = survivor
        .client
        .remove_device(phone.id(), first)
        .await
        .unwrap();
    survivor.client.edit(page()).unwrap();
    until(&survivor.client, |s| s.applied == 3).await;
    let ids = [owner.id(), phone.id(), survivor.id()];
    let (key, token) = (owner.profile.key.clone(), owner.profile.token.clone());
    let expected = survivor.client.snapshot().model.clone();
    drop((owner, phone, survivor));
    let decoded = LinkCode::parse_recovery(code).unwrap();
    let different = LinkCode::new(
        &decoded.endpoint,
        decoded.stream,
        decoded.permit(),
        Some(&Key::generate().encode()),
    )
    .unwrap()
    .encode_recovery()
    .unwrap();
    let mut wrong = Recovering::review(&different).unwrap();
    assert_eq!(wrong.advance().await, Err(DeviceError::RecoveryClosed));
    assert!(wrong.can_cancel());
    let mut claim = Recovering::review(code).unwrap();
    let mut contender = Recovering::review(code).unwrap();
    for state in [&mut claim, &mut contender] {
        assert!(state.can_cancel());
        state.advance().await.unwrap();
        assert!(!state.can_cancel() && state.finish().is_err());
        state.advance().await.unwrap(); // Receive the newer delivery history.
        assert!(!state.complete());
    }
    let mut lost = restored(&claim);
    lost.advance().await.unwrap();
    assert!(lost.complete());
    assert_eq!(contender.advance().await, Err(DeviceError::RecoveryClosed));
    assert!(contender.can_cancel());
    assert_eq!(
        Recovering::review(code).unwrap().advance().await,
        Err(DeviceError::RecoveryClosed)
    );
    let mut resumed = restored(&claim);
    resumed.advance().await.unwrap();
    let (recovered, keys) = resumed.finish().unwrap();
    assert!(!ids.contains(&recovered.binding.device));
    assert!(recovered.key == key && recovered.token != token);
    assert_eq!(keys.revision(), second);
    assert!(lost.finish().unwrap().0.token == recovered.token);
    let restored = Client::start_borrowed(&dir.path().join("restored"), &recovered, false).unwrap();
    restored.enable_personal(&recovered, Some(keys)).unwrap();
    restored.set_online(true);
    until(&restored, |s| s.applied == 3).await;
    assert_eq!(restored.snapshot().model, expected);
    assert_eq!(restored.devices().await.unwrap().devices.len(), 2);
    restored.remove_device(ids[2], second).await.unwrap();
    restored.edit(page()).unwrap();
    until(&restored, |s| s.applied == 4).await;
    let mut new_code = Backup::new(&restored).unwrap();
    new_code.reserve(&restored, &recovered).await.unwrap();
    for name in ["relay.sqlite", "relay.sqlite-wal"] {
        let bytes = std::fs::read(dir.path().join(name)).unwrap_or_default();
        for secret in [
            decoded.permit(),
            decoded.transfer_key().unwrap(),
            code,
            &key,
            &token,
            &recovered.token,
            new_code.code().unwrap(),
            "https://control.test/",
        ] {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|piece| piece == secret.as_bytes())
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_recovery_code_during_redemption_revokes_the_pending_claim() {
    use mellow_sync::{
        devices::{Backup, Recovering},
        link::Platform,
    };
    let (_dir, owner) = setup().await;
    let mut kit = Backup::new(&owner.client).unwrap();
    kit.reserve(&owner.client, &owner.profile).await.unwrap();
    let mut draft = Recovering::review(kit.code().unwrap()).unwrap();
    draft.advance().await.unwrap();
    let list = owner.client.devices().await.unwrap();
    let code = list
        .devices
        .iter()
        .find(|peer| peer.platform == Some(Platform::Recovery))
        .unwrap();
    let rotated = owner
        .client
        .remove_device(code.id, list.revision)
        .await
        .unwrap();
    assert_eq!(rotated.number, 1);
    assert_eq!(draft.advance().await, Err(DeviceError::RecoveryClosed));
    assert!(draft.can_cancel() && draft.finish().is_err());
    assert_eq!(owner.client.devices().await.unwrap().devices.len(), 1);
}
// This consumes the one-time setup file created by scripts/test-personal-sync.sh.
// All accounts, codes, browser data and relay storage are disposable.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "Requires a fresh test relay. Run scripts/test-personal-sync.sh."]
async fn personal_https_round_trip() {
    let path = std::env::var_os("MELLOW_DISPOSABLE_SETUP").expect("Use the test launcher");
    let code = zeroize::Zeroizing::new(std::fs::read_to_string(path).unwrap());
    personal_round_trip(&code, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn direct_tls_round_trip() {
    use mellow_wire::{direct::Identity, link::Transport};
    let identity = Identity::from_seed(&[21; 32]).unwrap();
    let dir = tempdir().unwrap();
    let mut relay = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = Transport::direct_endpoint(
        &listener.local_addr().unwrap().to_string(),
        identity.fingerprint(),
    )
    .unwrap();
    let code = relay.first_device(&endpoint, false).unwrap();
    tokio::spawn(mellow_relay::serve_direct(listener, relay, identity));
    personal_round_trip(&code.encode(), false).await;
}

async fn personal_round_trip(code: &str, external: bool) {
    use mellow_model::Parent;
    use mellow_sync::devices::{Backup, Recovering};
    use std::time::Instant;

    assert!(
        mellow_wire::link::LinkCode::parse(code)
            .unwrap()
            .endpoint
            .starts_with("wss://")
    );
    let mut setup = Joining::new(code).unwrap();
    setup.advance().await.unwrap();
    setup.advance().await.unwrap();
    let dir = tempdir().unwrap();
    let owner = Peer::start(&dir, &setup).await;
    assert_eq!(owner.client.snapshot().applied, 0);
    let mut peers = vec![owner];
    for i in 0..4 {
        let peer = peers[i].add(&dir).await;
        peers.push(peer);
    }
    let a = &peers[0].client;
    assert_eq!(a.devices().await.unwrap().devices.len(), 5);
    let mut backup = Backup::new(a).unwrap();
    backup.reserve(a, &peers[0].profile).await.unwrap();
    let folder = Id::new_v4();
    let mut seq = 0;
    let mut timings = vec![];
    let mut edit = async |command| {
        let start = Instant::now();
        let op = peers[seq as usize % 5].client.edit(command).unwrap();
        seq += 1;
        for peer in &peers {
            until(&peer.client, |s| s.applied == seq && s.pending == 0).await;
        }
        timings.push(start.elapsed());
        let target = a.snapshot().model.clone();
        for peer in &peers {
            let snapshot = peer.client.snapshot();
            assert_eq!(snapshot.model, target);
            assert_eq!(snapshot.conflicts, 0);
        }
        op
    };
    edit(Command::Folder {
        id: folder,
        title: "Trial folder".into(),
        at: Placement::end(HOME),
    })
    .await;
    for _ in 0..25 {
        let id = Id::new_v4();
        let prior = edit(Command::Open {
            id,
            title: "Trial tab".into(),
            url: "https://control.test/".into(),
            at: Placement::end(HOME),
        })
        .await;
        edit(Command::Navigate {
            id,
            prior,
            url: "https://control.test/next".into(),
        })
        .await;
        edit(Command::Move {
            id,
            prior,
            at: Placement {
                parent: Parent::Folder(folder),
                ..Placement::end(HOME)
            },
        })
        .await;
        edit(Command::close(id)).await;
    }
    timings.sort();
    println!(
        "Five clients on one host. {} edits from local command through all models. Median {:?}, p95 {:?}, worst {:?}.",
        timings.len(),
        timings[50],
        timings[95],
        timings[100]
    );
    let victim = &peers[4];
    a.remove_device(victim.id(), Revision::default())
        .await
        .unwrap();
    until(&victim.client, |s| {
        s.connection == Connection::Paused(Stop::Access)
    })
    .await;
    a.edit(page()).unwrap();
    until(&peers[1].client, |s| s.applied == seq + 1).await;

    let mut claim = Recovering::review(backup.code().unwrap()).unwrap();
    for _ in 0..3 {
        if claim.complete() {
            break;
        }
        claim.advance().await.unwrap();
    }
    let (fresh, keys) = claim.finish().unwrap();
    let restored = Client::start_borrowed(&dir.path().join("fresh"), &fresh, false).unwrap();
    restored.enable_personal(&fresh, Some(keys)).unwrap();
    restored.set_online(true);
    until(&restored, |s| s.applied == seq + 1).await;
    assert_eq!(restored.snapshot().model, a.snapshot().model);
    assert_eq!(victim.client.snapshot().applied, seq);
    restored.edit(page()).unwrap();
    until(a, |s| s.applied == seq + 2).await;
    assert_eq!(a.snapshot().model, restored.snapshot().model);
    #[cfg(not(target_os = "linux"))]
    let _ = external;
    #[cfg(target_os = "linux")]
    if external && let Some(path) = std::env::var_os("MELLOW_DRILL_SNAPSHOT") {
        drill::prepare(&peers[0], std::path::Path::new(&path)).await;
    }
}

#[cfg(target_os = "linux")]
#[path = "devices/drill.rs"]
mod drill;

#[path = "devices/checkpoint.rs"]
mod checkpoint;
#[path = "devices/join.rs"]
mod join;
#[path = "devices/large_history.rs"]
mod large_history;
#[path = "devices/previous.rs"]
mod previous;
#[cfg(all(feature = "restore", target_os = "linux"))]
#[path = "devices/restore.rs"]
mod restore_tests;
#[path = "devices/resume.rs"]
mod resume;
#[path = "devices/visits.rs"]
mod visits;

#[path = "devices/passwords.rs"]
mod passwords;
