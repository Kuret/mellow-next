use axum::serve::ListenerExt;
use mellow_model::{Command, HOME, Id, Placement};
use mellow_relay::{Log, router};
use mellow_sync::{Binding, Client, Connection, Key, Profile, Snapshot};
use mellow_wire::Stop;
use std::time::Duration;
use tempfile::tempdir;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn five_live_clients_replay_concurrent_offline_edits_before_resending() {
    let root = tempdir().unwrap();
    let path = root.path().join("relay.sqlite");
    let mut log = Log::create(&path).unwrap();
    let s = log.add_stream().unwrap();
    let key = Key::generate();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let profiles: Vec<_> = (0..5)
        .map(|_| {
            let (device, token) = log.enroll(s).unwrap();
            Profile {
                endpoint: endpoint.clone(),
                token,
                binding: Binding { stream: s, device },
                key: key.encode(),
            }
        })
        .collect();
    let revoked = profiles[2].binding.device;
    let task = tokio::spawn(async move {
        axum::serve(
            listener.tap_io(|tcp| tcp.set_nodelay(true).unwrap()),
            router(log),
        )
        .await
        .unwrap();
    });
    let peers: Vec<_> = profiles
        .into_iter()
        .enumerate()
        .map(|(i, profile)| {
            Client::start(&root.path().join(format!("{i}.sqlite")), profile).unwrap()
        })
        .collect();
    for p in &peers {
        until(p, |s| s.connection == Connection::Connected).await;
    }
    for p in &peers[..2] {
        p.set_online(false);
        until(p, |s| s.connection == Connection::Offline).await;
    }
    peers[3].lock().unwrap();
    for _ in 0..72 {
        peers[0].edit(page()).unwrap();
    }
    peers[1].edit(page()).unwrap();
    peers[4].edit(page()).unwrap();
    until(&peers[3], |s| s.received == 1).await;
    assert_eq!(peers[3].snapshot().applied, 0);
    assert!(peers[3].snapshot().model.is_none());
    peers[0].set_online(true);
    peers[1].set_online(true);
    for p in &peers {
        until(p, |s| s.received == 74 && s.pending == 0).await;
    }
    peers[3].unlock(key).unwrap();
    for p in &peers {
        assert_eq!(p.snapshot().model, peers[0].snapshot().model);
        assert_eq!(p.snapshot().model.as_ref().unwrap().nodes.len(), 74);
    }
    Log::open(&path).unwrap().revoke(revoked).unwrap();
    peers[4].edit(page()).unwrap();
    until(&peers[2], |s| {
        s.connection == Connection::Paused(Stop::Access)
    })
    .await;
    assert_eq!(peers[2].snapshot().received, 74);
    peers[2].edit(page()).unwrap();
    assert_eq!(peers[2].snapshot().pending, 1);
    peers[2].set_online(true);
    until(&peers[2], |s| {
        s.connection == Connection::Paused(Stop::Access)
    })
    .await;
    assert_eq!(peers[2].snapshot().pending, 1);
    until(&peers[3], |s| s.received == 75).await;
    task.abort();
}
