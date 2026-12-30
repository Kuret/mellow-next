use axum::serve::ListenerExt;
use mellow_model::{Command, HOME, Id, Placement};
use mellow_relay::{Log, router};
use mellow_sync::{Binding, Client, Connection, Key, Profile, Snapshot};
use mellow_wire::Stop;
use std::time::Duration;
use tempfile::tempdir;
use tokio::{net::TcpListener, time::timeout};

#[path = "network/frames.rs"]
mod frames;
#[path = "network/handoff.rs"]
mod handoff;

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

#[tokio::test]
async fn resolving_a_rejected_edit_saves_the_decision_only_if_the_new_command_commits() {
    let dir = tempdir().unwrap();
    let client = Client::start_with_network(
        &dir.path().join("offline.sqlite"),
        Profile {
            endpoint: "ws://127.0.0.1:8080/v1/live".into(),
            token: Key::generate().encode(),
            key: Key::generate().encode(),
            binding: Binding {
                device: Id::new_v4(),
                stream: mellow_wire::Stream {
                    server: Id::new_v4(),
                    epoch: Id::new_v4(),
                    scope: Id::new_v4(),
                },
            },
        },
        false,
    )
    .unwrap();
    let decide = |next: Option<Command>| {
        client.resolve_lost(200, |_, _, record: &mut u32| {
            *record += 1;
            Ok(next)
        })
    };
    let read = || client.review_lost(200, |_, _, record: &u32| *record);
    let insert = page();
    decide(Some(insert.clone())).unwrap();
    assert_eq!(read().unwrap(), 1);
    assert_eq!(client.snapshot().pending, 1);
    assert!(decide(Some(insert)).is_err());
    assert_eq!(read().unwrap(), 1);
    decide(None).unwrap();
    assert_eq!(read().unwrap(), 2);
    assert_eq!(client.snapshot().pending, 1);
    client.lock().unwrap();
    assert!(read().is_err());
    assert!(decide(None).is_err());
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
    let roster = mellow_relay::Presence::default();
    let service = router(log).layer(axum::Extension(roster.clone()));
    let task = tokio::spawn(async move {
        axum::serve(
            listener.tap_io(|tcp| tcp.set_nodelay(true).unwrap()),
            service,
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
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !roster.connected(revoked) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for p in &peers[..2] {
        p.set_online(false);
        until(p, |s| s.connection == Connection::Offline).await;
    }
    for peer in &peers {
        let health = peer.health();
        assert!(health.contact_age.is_some());
        assert!(health.upload.is_none() && health.busy_for.is_none());
    }
    peers[3].lock().unwrap();
    for _ in 0..72 {
        peers[0].edit(page()).unwrap();
    }
    assert!(peers[0].health().busy_for.is_some());
    assert!(peers[0].health().upload.is_none());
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
    assert_eq!(peers[3].snapshot().last_edit, None);
    assert!(peers[0].health().busy_for.is_none());
    assert!(peers[0].health().upload.is_some());
    assert!(peers[3].health().upload.is_none());
    peers[3].unlock(key).unwrap();
    let latest = peers[0].snapshot().last_edit.unwrap();
    for p in &peers {
        assert_eq!(p.snapshot().last_edit, Some(latest));
        assert_eq!(p.snapshot().model, peers[0].snapshot().model);
        assert_eq!(p.snapshot().model.as_ref().unwrap().nodes.len(), 74);
    }
    Log::open(&path).unwrap().revoke(revoked).unwrap();
    peers[4].edit(page()).unwrap();
    until(&peers[2], |s| {
        s.connection == Connection::Paused(Stop::Access)
    })
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while roster.connected(revoked) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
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
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_and_duplicate_receipts_do_not_stall_a_long_queue() {
    use futures_util::{SinkExt, StreamExt};
    use mellow_wire::{Entry, Reply, Request, Stream};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    // Cover both byte-limited windows and several full windows of
    // short edits. A duplicate receipt must only free capacity once.
    const TOTAL: u64 = 690;
    let root = tempdir().unwrap();
    let stream = Stream {
        server: Id::new_v4(),
        epoch: Id::new_v4(),
        scope: Id::new_v4(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let profile = Profile {
        endpoint,
        token: Key::generate().encode(),
        key: Key::generate().encode(),
        binding: Binding {
            device: Id::new_v4(),
            stream,
        },
    };
    let client =
        Client::start_with_network(&root.path().join("peer.sqlite"), profile, false).unwrap();
    client
        .edit_batch(|_, push| {
            for n in 0..TOTAL {
                let mut command = page();
                if let Command::Open { url, .. } = &mut command
                    && n < 100
                {
                    url.push_str(&"x".repeat(8000));
                }
                push(command);
            }
            Ok(())
        })
        .unwrap();
    let emulator = tokio::spawn(async move {
        let wire = |reply: Reply| Message::Text(serde_json::to_string(&reply).unwrap().into());
        let (tcp, _) = listener.accept().await.unwrap();
        tcp.set_nodelay(true).unwrap();
        let mut ws = accept_async(tcp).await.unwrap();
        let request =
            |msg: Message| serde_json::from_str::<Request>(msg.to_text().unwrap()).unwrap();
        assert!(matches!(
            request(ws.next().await.unwrap().unwrap()),
            Request::Follow { cursor: 0, .. }
        ));
        ws.send(wire(Reply::Watermark {
            stream,
            head: 0,
            checkpoint: None,
            frames: None,
            frame_counts: None,
            compact: None,
        }))
        .await
        .unwrap();
        for seq in 1..=TOTAL {
            let Request::Push(envelope) = request(ws.next().await.unwrap().unwrap()) else {
                panic!("Expected a push.")
            };
            assert_eq!(envelope.header.counter, seq);
            let op = envelope.header.op;
            if seq.is_multiple_of(9) {
                for _ in 0..2 {
                    ws.send(wire(Reply::Receipt { op, seq })).await.unwrap();
                }
            }
            let entry = wire(Reply::Entry(Entry { seq, envelope }));
            ws.send(entry.clone()).await.unwrap();
            if seq.is_multiple_of(7) {
                ws.send(entry).await.unwrap();
            }
            if seq.is_multiple_of(11) {
                ws.send(wire(Reply::Receipt { op, seq })).await.unwrap();
            }
        }
        ws.send(wire(Reply::Watermark {
            stream,
            head: TOTAL,
            checkpoint: None,
            frames: None,
            frame_counts: None,
            compact: None,
        }))
        .await
        .unwrap();
        let _ = ws.next().await;
    });
    client.set_online(true);
    until(&client, |s| s.applied == TOTAL && s.pending == 0).await;
    let snapshot = client.snapshot();
    assert_eq!(snapshot.connection, Connection::Connected);
    assert_eq!(snapshot.model.as_ref().unwrap().nodes.len(), TOTAL as usize);
    assert_eq!(snapshot.conflicts, 0);
    assert!(client.health().upload.is_some());
    assert!(client.health().busy_for.is_none());
    emulator.abort();
}
// The first socket loses contact in the middle of a full upload. The
// server committed more than it echoed, and received more than it saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn interrupted_upload_replays_only_uncommitted_edits_after_restart() {
    use futures_util::{SinkExt, StreamExt};
    use mellow_wire::{Entry, Reply, Request, Stream};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    const TOTAL: u64 = 360;
    const SENT: u64 = 200;
    const COMMITTED: u64 = 170;
    const ECHOED: u64 = 123;
    let root = tempdir().unwrap();
    let path = root.path().join("peer.sqlite");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = Stream {
        server: Id::new_v4(),
        epoch: Id::new_v4(),
        scope: Id::new_v4(),
    };
    let profile = Profile {
        endpoint: format!("ws://{}/v1/live", listener.local_addr().unwrap()),
        token: Key::generate().encode(),
        key: Key::generate().encode(),
        binding: Binding {
            device: Id::new_v4(),
            stream,
        },
    };
    let client = Client::start_borrowed(&path, &profile, false).unwrap();
    client
        .edit_batch(|_, push| {
            for _ in 0..TOTAL {
                push(page());
            }
            Ok(())
        })
        .unwrap();
    let expected = client.snapshot().model.clone();
    let reply = |msg: Reply| Message::Text(serde_json::to_string(&msg).unwrap().into());
    let watermark = |head| {
        reply(Reply::Watermark {
            stream,
            head,
            checkpoint: None,
            frames: None,
            frame_counts: None,
            compact: None,
        })
    };
    let request = |msg: Message| serde_json::from_str::<Request>(msg.to_text().unwrap()).unwrap();
    timeout(Duration::from_secs(12), async {
        client.set_online(true);
        let mut first = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        assert!(matches!(
            request(first.next().await.unwrap().unwrap()),
            Request::Follow { cursor: 0, .. }
        ));
        first.send(watermark(0)).await.unwrap();
        let mut sent = Vec::new();
        // Wait for the whole queue of 200 small edits without issuing a
        // receipt. This would stall with the old 32-message window.
        for seq in 1..=SENT {
            let frame = first.next().await.unwrap().unwrap();
            let Request::Push(envelope) = request(frame.clone()) else {
                panic!("Expected an edit.")
            };
            assert_eq!(envelope.header.counter, seq);
            sent.push((frame, Entry { seq, envelope }));
        }
        for (_, entry) in sent.iter().take(COMMITTED as usize) {
            let message = if entry.seq <= ECHOED {
                Reply::Entry(entry.clone())
            } else {
                Reply::Receipt {
                    op: entry.envelope.header.op,
                    seq: entry.seq,
                }
            };
            first.send(reply(message)).await.unwrap();
        }
        until(&client, |s| s.applied == ECHOED).await;
        let db = rusqlite::Connection::open(&path).unwrap();
        loop {
            let highest: u64 = db
                .query_row("SELECT COALESCE(MAX(receipt), 0) FROM journal", [], |row| {
                    row.get(0)
                })
                .unwrap();
            if highest == COMMITTED {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(db);
        assert_eq!(client.snapshot().pending as u64, TOTAL - ECHOED);
        drop(client);
        drop(first);

        let next = Client::start_borrowed(&path, &profile, true).unwrap();
        let mut second = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let Request::Follow { cursor, .. } = request(second.next().await.unwrap().unwrap()) else {
            panic!("Expected a replay request.")
        };
        assert_eq!(cursor, ECHOED - 1);
        for (_, entry) in &sent[cursor as usize..COMMITTED as usize] {
            second
                .send(reply(Reply::Entry(entry.clone())))
                .await
                .unwrap();
        }
        second.send(watermark(COMMITTED)).await.unwrap();
        for seq in COMMITTED + 1..=TOTAL {
            let frame = second.next().await.unwrap().unwrap();
            if seq <= SENT {
                assert_eq!(frame, sent[seq as usize - 1].0);
            }
            let Request::Push(envelope) = request(frame) else {
                panic!("Expected an edit.")
            };
            assert_eq!(envelope.header.counter, seq);
            second
                .send(reply(Reply::Entry(Entry { seq, envelope })))
                .await
                .unwrap();
        }
        until(&next, |s| s.applied == TOTAL && s.pending == 0).await;
        assert_eq!(next.snapshot().conflicts, 0);
        assert_eq!(next.snapshot().model, expected);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_restored_relay_that_has_caught_up_to_a_different_tip_pauses_before_upload() {
    use mellow_relay::Commit;
    use mellow_sync::Replica;
    use std::path::Path;
    let dir = tempdir().unwrap();
    let mut log = Log::create(&dir.path().join("relay.sqlite")).unwrap();
    let stream = log.add_stream().unwrap();
    let (a, token) = log.enroll(stream).unwrap();
    let (b, _) = log.enroll(stream).unwrap();
    let binding = Binding { device: a, stream };
    let backup = dir.path().join("old.sqlite");
    log.backup(&backup).unwrap();
    let path = dir.path().join("peer.sqlite");
    let key = Key::generate().encode();

    // Save an accepted edit, then make an offline change. The restored relay
    // has the right identity, epoch and length but the accepted edit is gone.
    let mut db = Replica::open(&path, binding, Key::decode(&key).unwrap()).unwrap();
    let first = db.local(page()).unwrap();
    let Commit::Fresh(entry) = log.append(a, stream, first).unwrap().unwrap() else {
        unreachable!()
    };
    db.receive(entry).unwrap();
    let pending = db.local(page()).unwrap();
    db.checkpoint().unwrap();
    drop(db);
    let mut restored = Log::open(&backup).unwrap();
    let mut peer = Replica::open(
        Path::new(":memory:"),
        Binding { device: b, stream },
        Key::decode(&key).unwrap(),
    )
    .unwrap();
    let different = peer.local(page()).unwrap();
    restored.append(b, stream, different).unwrap().unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router(restored)).await.unwrap() });
    let client = Client::start(
        &path,
        Profile {
            binding,
            token,
            endpoint,
            key,
        },
    )
    .unwrap();
    until(&client, |s| {
        matches!(s.connection, Connection::Connected | Connection::Paused(_))
    })
    .await;
    let state = client.snapshot();
    assert_eq!(state.connection, Connection::Paused(Stop::Rollback));
    assert_eq!(state.pending, 1);
    assert_eq!(state.received, 1);
    assert_eq!(state.last_edit, Some(pending.header.op));
    assert_eq!(
        Log::open(&backup).unwrap().follow(a, stream, 1).unwrap(),
        Ok(1)
    );
    task.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn locked_stream_accumulates_ciphertext_without_delaying_the_same_devices_main_stream() {
    let dir = tempdir().unwrap();
    let relay = dir.path().join("relay.sqlite");
    let mut log = Log::create(&relay).unwrap();
    let ordinary = log.add_stream().unwrap();
    let space = mellow_wire::Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..ordinary
    };
    let main_key = Key::generate();
    let space_key = Key::generate();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let users = [log.enroll(ordinary).unwrap(), log.enroll(ordinary).unwrap()];
    let task = tokio::spawn(async move { axum::serve(listener, router(log)).await.unwrap() });
    let profile = |i: usize| Profile {
        endpoint: endpoint.clone(),
        token: users[i].1.clone(),
        binding: Binding {
            device: users[i].0,
            stream: ordinary,
        },
        key: main_key.encode(),
    };
    let start = |i: usize| {
        let main = Client::start(&dir.path().join(format!("main{i}")), profile(i)).unwrap();
        let private = Client::start_space(
            &dir.path().join(format!("space{i}")),
            profile(i),
            space,
            Key::decode(&space_key.encode()).unwrap(),
            true,
        )
        .unwrap();
        (main, private)
    };
    let (a, x) = start(0);
    let (b, y) = start(1);
    for p in [&a, &b, &x, &y] {
        until(p, |s| s.connection == Connection::Connected).await;
    }
    y.lock().unwrap();
    for _ in 0..95 {
        x.edit(page()).unwrap();
    }
    b.edit(page()).unwrap();
    until(&a, |s| s.applied == 1).await;
    until(&y, |s| s.received == 95).await;
    assert!(y.snapshot().model.is_none());
    assert_eq!(y.snapshot().applied, 0);
    assert_eq!(a.snapshot().model.as_ref().unwrap().nodes.len(), 1);
    assert!(y.unlock(main_key).is_err());
    assert!(y.snapshot().model.is_none());
    y.unlock(space_key).unwrap();
    until(&x, |s| s.applied == 95).await;
    assert_eq!(y.snapshot().model, x.snapshot().model);
    let db = Log::open(&relay).unwrap();
    assert_eq!(db.follow(users[0].0, ordinary, 0).unwrap(), Ok(1));
    assert_eq!(db.follow(users[1].0, space, 0).unwrap(), Ok(95));
    db.revoke(users[1].0).unwrap();
    a.edit(page()).unwrap();
    x.edit(page()).unwrap();
    for p in [&b, &y] {
        until(p, |s| s.connection == Connection::Paused(Stop::Access)).await;
    }
    assert_eq!(b.snapshot().received, 1);
    assert_eq!(y.snapshot().received, 95);
    task.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn bad_locked_tail_pauses_only_that_space_even_on_reconnect_or_restart() {
    use mellow_sync::Replica;
    let dir = tempdir().unwrap();
    let relay = dir.path().join("relay.sqlite");
    let path = dir.path().join("child.sqlite");
    let mut log = Log::create(&relay).unwrap();
    let ordinary = log.add_stream().unwrap();
    let child = mellow_wire::Stream {
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
        ..ordinary
    };
    let (device, token) = log.enroll(ordinary).unwrap();
    let (writer, _) = log.enroll(ordinary).unwrap();
    let (other, _) = log.enroll(ordinary).unwrap();
    let secret = Key::generate().encode();
    let key = || Key::decode(&secret).unwrap();
    Replica::open(
        &path,
        Binding {
            stream: child,
            device,
        },
        key(),
    )
    .unwrap();
    for (author, credential) in [(writer, key()), (other, Key::generate())] {
        assert!(
            log.follow_space(author, ordinary, child, 0, true)
                .unwrap()
                .is_ok()
        );
        let mut replica = Replica::open(
            std::path::Path::new(":memory:"),
            Binding {
                stream: child,
                device: author,
            },
            credential,
        )
        .unwrap();
        log.append(author, child, replica.local(page()).unwrap())
            .unwrap()
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router(log)).await.unwrap() });
    let parent = Profile {
        endpoint,
        token,
        binding: Binding {
            device,
            stream: ordinary,
        },
        key: Key::generate().encode(),
    };
    let root = Client::start_borrowed(&dir.path().join("root.sqlite"), &parent, true).unwrap();
    let private = Client::resume_locked_space(&path, parent.credential(), child, false).unwrap();
    private.inherit_delivery(&root).unwrap();
    private.set_online(true);
    until(&private, |s| {
        s.received == 2 && s.connection == Connection::Connected
    })
    .await;
    assert!(private.snapshot().model.is_none());
    assert!(private.unlock(Key::generate()).is_err());
    assert!(private.snapshot().model.is_none());
    private.unlock(key()).unwrap();
    let paused = |peer: &Client, count| {
        let v = peer.snapshot();
        assert_eq!(v.held, Some(Stop::Invalid));
        assert_eq!(v.connection, Connection::Paused(Stop::Invalid));
        assert_eq!((v.applied, v.received, v.pending), (1, 2, count));
        assert_eq!(v.model.as_ref().unwrap().nodes.len(), count + 1);
    };
    paused(&private, 0);
    private.edit(page()).unwrap();
    private.set_online(false);
    private.set_online(true);
    root.edit(page()).unwrap();
    until(&root, |s| s.applied == 1 && s.pending == 0).await;
    paused(&private, 1);
    private.checkpoint().unwrap();
    drop(private);
    let reopened = Client::start_space(&path, parent.credential(), child, key(), true).unwrap();
    paused(&reopened, 1);
    reopened.edit(page()).unwrap();
    root.edit(page()).unwrap();
    until(&root, |s| s.applied == 2 && s.pending == 0).await;
    paused(&reopened, 2);
    assert_eq!(
        Log::open(&relay).unwrap().follow(device, child, 0).unwrap(),
        Ok(2)
    );
    task.abort();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn detecting_a_rewound_log_stops_the_whole_profile() {
    use mellow_sync::Replica;
    for root_lost_edits in [true, false] {
        let dir = tempdir().unwrap();
        let relay = dir.path().join("relay.sqlite");
        let mut log = Log::create(&relay).unwrap();
        let root = log.add_stream().unwrap();
        let (device, token) = log.enroll(root).unwrap();
        let space = || mellow_wire::Stream {
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
            ..root
        };
        let child = space();
        let other = space();
        for stream in [child, other] {
            assert_eq!(
                log.follow_space(device, root, stream, 0, true).unwrap(),
                Ok(0)
            );
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router(log)).await.unwrap() });
        let profile = Profile {
            endpoint,
            token,
            binding: Binding {
                device,
                stream: root,
            },
            key: Key::generate().encode(),
        };
        let ordinary = dir.path().join("ordinary.sqlite");
        let private = dir.path().join("private.sqlite");
        let child_key = Key::generate().encode();
        let (path, stream, key) = if root_lost_edits {
            (&ordinary, root, &profile.key)
        } else {
            (&private, child, &child_key)
        };
        // One local, fully acknowledged edit is absent on the restored server.
        let mut prior =
            Replica::open(path, Binding { stream, device }, Key::decode(key).unwrap()).unwrap();
        let envelope = prior.local(page()).unwrap();
        prior
            .receive(mellow_wire::Entry { seq: 1, envelope })
            .unwrap();
        drop(prior);
        let parent = Client::start_borrowed(&ordinary, &profile, false).unwrap();
        let a = Client::start_space(
            &private,
            profile.credential(),
            child,
            Key::decode(&child_key).unwrap(),
            false,
        )
        .unwrap();
        let b = Client::start_space(
            &dir.path().join("other.sqlite"),
            profile.credential(),
            other,
            Key::generate(),
            false,
        )
        .unwrap();
        b.inherit_delivery(&parent).unwrap();
        if root_lost_edits {
            a.inherit_delivery(&parent).unwrap();
            // Startup can schedule waiting children before the root. Neither
            // may create a new branch on an older copy of this account.
            a.edit(page()).unwrap();
            b.edit(page()).unwrap();
            a.set_online(true);
            b.set_online(true);
            until(&b, |v| v.connection != Connection::Offline).await;
            parent.set_online(true);
        } else {
            parent.set_online(true);
            b.set_online(true);
            until(&b, |v| v.connection == Connection::Connected).await;
            a.inherit_delivery(&parent).unwrap();
            a.set_online(true);
        }
        let paused = |s: &Snapshot| s.connection == Connection::Paused(Stop::Rollback);
        for client in [&parent, &a, &b] {
            until(client, paused).await;
            client.edit(page()).unwrap();
            client.set_online(false);
            until(client, |v| v.connection == Connection::Offline).await;
            client.set_online(true);
            until(client, paused).await;
            assert!(client.snapshot().pending >= 1);
            assert!(client.snapshot().model.is_some());
        }
        let db = Log::open(&relay).unwrap();
        for stream in [root, child, other] {
            assert_eq!(db.follow(device, stream, 0).unwrap(), Ok(0));
        }
        drop((parent, a, b));
        // A restart shouldn't need a Space password or any child connection
        // to notice a rollback before sending ordinary edits.
        let parent = Client::start_borrowed(&ordinary, &profile, false).unwrap();
        let cold =
            Client::resume_locked_space(&private, profile.credential(), child, false).unwrap();
        cold.inherit_delivery(&parent).unwrap();
        parent.set_online(true);
        until(&parent, |s| paused(s) || s.pending == 0).await;
        assert!(paused(&parent.snapshot()));
        assert!(cold.snapshot().model.is_none());
        assert_eq!(db.follow(device, root, 0).unwrap(), Ok(0));
        task.abort();
    }
}
