//! First-sync and offline catch-up comparisons against a private TLS
//! endpoint. Each test uses distinct devices on one disposable account.
use super::{
    checkpoint::{journal, stored},
    *,
};
use mellow_model::{Axis, Pane, Parent};
use mellow_wire::{direct::Identity, link::Transport};
use std::time::Instant;

const AT: u64 = 10_000;
const TAIL: u64 = 37;

async fn upload_edits(client: &Client, through: u64) {
    let root = Placement::end(HOME);
    let outer = Id::new_v4();
    let inner = Id::new_v4();
    let child = Placement {
        parent: Parent::Folder(inner),
        ..root
    };
    let open = |id| Command::Open {
        id,
        title: "Page".into(),
        url: "https://control.test/".into(),
        at: root,
    };
    client
        .edit_batch(|_, add| {
            add(Command::Folder {
                id: outer,
                title: "Browse".into(),
                at: root,
            });
            add(Command::Folder {
                id: inner,
                title: "Labs".into(),
                at: Placement {
                    parent: Parent::Folder(outer),
                    ..root
                },
            });
            for n in 0..1999 {
                let id = Id::new_v4();
                let prior = add(open(id));
                add(Command::Navigate {
                    id,
                    prior,
                    url: format!("https://control.test/{n}"),
                });
                add(Command::Rename {
                    id,
                    prior,
                    title: format!("Experiment {n}"),
                });
                add(Command::Move {
                    id,
                    prior,
                    at: child,
                });
                add(Command::close(id));
            }
            let a = Id::new_v4();
            let b = Id::new_v4();
            add(open(a));
            add(open(b));
            let leaf = |tab| {
                Box::new(Pane::Tab {
                    tab,
                    pane: Id::new_v4(),
                })
            };
            add(Command::Grid {
                id: Id::new_v4(),
                space: HOME,
                prior: None,
                tree: Some(Pane::Split {
                    divider: Id::new_v4(),
                    axis: Axis::Horizontal,
                    first_percent: 40,
                    first: leaf(a),
                    second: leaf(b),
                }),
            });
            Ok(())
        })
        .unwrap();

    // This is setup, before the timed join. Require progress on a busy disk
    // within the usual timeout for each thousand edits, then an empty outbox.
    for count in (1_000..AT).step_by(1_000) {
        until(client, |s| s.applied >= through - AT + count).await;
    }
    until(client, |s| s.applied == through && s.pending == 0).await;
}

async fn admitted(owner: &Peer) -> Joining {
    let (mut invite, mut joining) = owner.invite().await;
    joining.advance().await.unwrap();
    invite.advance(&owner.profile).await.unwrap();
    joining
}

async fn measure(dir: &TempDir, owner: &Peer, admitted: &Joining, first: u64) -> Duration {
    let start = Instant::now();
    let peer = Peer::start(dir, admitted).await;
    let elapsed = start.elapsed();
    let view = peer.client.snapshot();
    assert_eq!(view.model, owner.client.snapshot().model);
    assert_eq!(view.applied, AT + TAIL);
    assert_eq!(view.conflicts, 0);
    assert_eq!(view.pending, 0);
    assert_eq!(
        journal(&dir.path().join(peer.id().to_string())),
        (first, AT + TAIL - first + 1)
    );
    elapsed
}

pub(super) async fn direct() -> (TempDir, Peer, Revision) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("relay.sqlite");
    let mut relay = Log::create(&path).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let identity = Identity::from_seed(&[19; 32]).unwrap();
    let endpoint = Transport::direct_endpoint(
        &listener.local_addr().unwrap().to_string(),
        identity.fingerprint(),
    )
    .unwrap();
    let code = relay.first_device(&endpoint, false).unwrap();
    tokio::spawn(mellow_relay::serve_direct(listener, relay, identity));
    let mut joining = Joining::new(&code.encode()).unwrap();
    joining.advance().await.unwrap();
    joining.advance().await.unwrap();
    let owner = Peer::start(&dir, &joining).await;
    let lost = owner.add(&dir).await;
    let revision = owner
        .client
        .remove_device(lost.id(), Revision::default())
        .await
        .unwrap();
    (dir, owner, revision)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "Run the 10,000-edit first-sync comparison in release mode"]
async fn direct_tls_first_sync() {
    let (dir, owner, revision) = direct().await;
    let path = dir.path().join("relay.sqlite");
    let stream = owner.profile.binding.stream;
    upload_edits(&owner.client, AT).await;
    let (_, body) = stored(&dir, stream, AT, revision).await;
    for _ in 0..TAIL {
        owner.client.edit(page()).unwrap();
    }
    until(&owner.client, |s| s.applied == AT + TAIL).await;
    let quick = admitted(&owner).await;
    let full = admitted(&owner).await;
    let fast = measure(&dir, &owner, &quick, AT).await;
    let db = rusqlite::Connection::open(path).unwrap();
    let prefix: u64 = db
        .query_row(
            "SELECT SUM(length(envelope)) FROM log WHERE seq<=?",
            [AT],
            |r| r.get(0),
        )
        .unwrap();
    // Drop only the disposable cache to exercise the exact same server with
    // normal full replay. The authoritative log remains complete.
    assert_eq!(db.execute("DELETE FROM join_checkpoint", []).unwrap(), 1);
    let baseline = measure(&dir, &owner, &full, 1).await;
    println!(
        "Local direct TLS. New profiles reached the same model at {}. The first {AT} encrypted edits used {prefix} bytes in the log. The checkpoint used {} bytes. Joined in {fast:?} with the checkpoint and {baseline:?} with full replay.",
        AT + TAIL,
        body.len()
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "Run the 10,000-edit offline catch-up comparison in release mode"]
async fn direct_tls_returning_authors() {
    let (dir, owner, revision) = direct().await;
    let stream = owner.profile.binding.stream;
    let quick = owner.add(&dir).await;
    let full = owner.add(&dir).await;
    for device in [&quick, &full] {
        device.client.edit(page()).unwrap();
    }
    for device in [&owner, &quick, &full] {
        until(&device.client, |s| s.applied == 2 && s.pending == 0).await;
    }
    for device in [&quick, &full] {
        device.client.set_online(false);
        until(&device.client, |s| s.connection == Connection::Offline).await;
    }
    let at = AT + 2;
    upload_edits(&owner.client, at).await;
    let (_, body) = stored(&dir, stream, at, revision).await;
    for _ in 0..TAIL {
        owner.client.edit(page()).unwrap();
    }
    until(&owner.client, |s| s.applied == at + TAIL).await;
    let db = rusqlite::Connection::open(dir.path().join("relay.sqlite")).unwrap();
    let mut measurements = vec![];
    for (device, rows) in [(&quick, 3 + TAIL), (&full, at + TAIL)] {
        let start = Instant::now();
        device.client.set_online(true);
        until(&device.client, |s| {
            s.connection == Connection::Connected && s.applied == at + TAIL
        })
        .await;
        measurements.push(start.elapsed());
        let view = device.client.snapshot();
        assert_eq!(view.model, owner.client.snapshot().model);
        assert_eq!((view.conflicts, view.pending), (0, 0));
        assert_eq!(
            journal(&dir.path().join(device.id().to_string())),
            (1, rows)
        );
        let closed = device
            .client
            .read_local::<Vec<mellow_sync::recovery::ClosedTab>>(mellow_sync::recovery::CLOSED)
            .unwrap();
        assert!(closed.is_empty());
        if rows == 3 + TAIL {
            assert_eq!(db.execute("DELETE FROM join_checkpoint", []).unwrap(), 1);
        }
    }
    let bytes: u64 = db
        .query_row(
            "SELECT SUM(length(envelope)) FROM log WHERE seq>2 AND seq<=?",
            [at],
            |r| r.get(0),
        )
        .unwrap();
    println!(
        "Local direct TLS. Returning authors missed {} edits. The {AT} edits covered by the checkpoint used {bytes} bytes in the log. The checkpoint used {} bytes. Reconnected in {:?} with the checkpoint and {:?} with full replay.",
        AT + TAIL,
        body.len(),
        measurements[0],
        measurements[1]
    );
}
