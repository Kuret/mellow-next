//! HTTPS and direct TLS drill for the packaged relay. Called only by the explicit
//! disposable test in scripts/test-personal-sync.sh.
use super::{Connection, Peer, Stream, page, tempdir, until};
use mellow_model::Command;
use mellow_sync::{
    Client, Key,
    devices::{Backup, DeviceError, Recovering},
};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};
use zeroize::Zeroizing;

const PASSWORD: &str = "Evening at the test station";

pub(super) async fn prepare(owner: &Peer, path: &Path) {
    let dir = tempdir().unwrap();
    let root = owner.profile.binding.stream;
    let (entry, key) = Key::protect_space(root, PASSWORD).unwrap();
    let child = Stream {
        server: root.server,
        scope: entry.id,
        epoch: entry.epoch,
    };
    owner.client.edit(Command::Protect(entry)).unwrap();
    let vault = owner.child(&dir, child, &key.encode()).await;
    vault.edit(page()).unwrap();
    until(&vault, |s| s.applied == 1 && s.pending == 0).await;
    until(&owner.client, |s| s.applied == 104 && s.pending == 0).await;
    let mut slot = Backup::new(&owner.client).unwrap();
    slot.reserve(&owner.client, &owner.profile).await.unwrap();
    let mut file = fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    writeln!(file, "{}", slot.code().unwrap()).unwrap();
    file.sync_all().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Use the packaged restore drill with fresh, private test files"]
async fn join_rebuilt_relay() {
    let file = |name| {
        let path = std::env::var_os(name).expect("Use the disposable restore drill");
        Zeroizing::new(fs::read_to_string(path).unwrap())
    };
    let old = file("MELLOW_DRILL_SNAPSHOT");
    let new = file("MELLOW_DRILL_FRESH");
    let mut spent = Recovering::review(&old).unwrap();
    let mut fresh = Recovering::review(&new).unwrap();
    assert!(fresh.endpoint().unwrap().starts_with("wss://"));
    let previous = spent.endpoint().unwrap();
    let next = fresh.endpoint().unwrap();
    use mellow_wire::link::Transport;
    match (Transport::parse(&previous), Transport::parse(&next)) {
        (Some(Transport::Direct(old)), Some(Transport::Direct(new))) => {
            assert_ne!(old, new);
            assert_eq!(previous.split("/v1/").next(), next.split("/v1/").next());
            // The old pin prevents even the first authenticated request.
            assert_eq!(spent.advance().await, Err(DeviceError::Offline));
        }
        (Some(Transport::Proxy), Some(Transport::Proxy)) => {
            assert_eq!(previous, next);
            assert_eq!(spent.advance().await, Err(DeviceError::RecoveryClosed));
        }
        _ => panic!("Recovery must preserve the test transport."),
    }
    fresh.advance().await.unwrap();
    fresh.advance().await.unwrap();
    let (profile, keys) = fresh.finish().unwrap();
    let dir = tempdir().unwrap();
    let client = Client::start_borrowed(&dir.path().join("fresh"), &profile, false).unwrap();
    client.enable_personal(&profile, Some(keys)).unwrap();
    client.set_online(true);
    until(&client, |s| {
        s.applied == 104 && s.connection == Connection::Connected
    })
    .await;
    let first = Peer { client, profile };
    let snapshot = first.client.snapshot();
    let model = snapshot.model.as_ref().unwrap();
    assert_eq!(model.nodes.len(), 3);
    assert_eq!(model.closed.len(), 25);
    assert_eq!(model.protected.len(), 1);
    let entry = &model.protected[0];
    let account = first.profile.binding.stream;
    let child = Stream {
        server: account.server,
        scope: entry.id,
        epoch: entry.epoch,
    };
    // The direct TLS drill restored this Space from an offline key file.
    // The proxy drill required the original password.
    let password = if matches!(
        Transport::parse(&first.profile.endpoint),
        Some(Transport::Direct(_))
    ) {
        assert!(Key::open_space(account, entry, PASSWORD).is_err());
        "Morning on the new platform"
    } else {
        PASSWORD
    };
    let key = Key::open_space(account, entry, password).unwrap();
    let vault = first.child(&dir, child, &key.encode()).await;
    until(&vault, |s| s.applied == 1).await;
    assert_eq!(vault.snapshot().model.as_ref().unwrap().nodes.len(), 1);
    assert_eq!(first.client.devices().await.unwrap().devices.len(), 1);
    assert_eq!(
        Recovering::review(&new).unwrap().advance().await,
        Err(DeviceError::RecoveryClosed)
    );
    let second = first.add(&dir).await;
    until(&second.client, |s| s.applied == 104).await;
    assert_eq!(second.client.snapshot().model, snapshot.model);
    second.client.edit(page()).unwrap();
    until(&first.client, |s| s.applied == 105).await;
    println!(
        "A new device recovered the folder, 25 closures, two tabs and a protected tab. A second device joined and edited the restored list."
    );
}
