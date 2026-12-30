use super::*;
use mellow_wire::checkpoint::{CHUNK, INTERVAL, Point};
use rusqlite::{Connection as Db, OptionalExtension};

pub(super) async fn stored(
    dir: &TempDir,
    stream: Stream,
    target: u64,
    revision: Revision,
) -> (Point, Vec<u8>) {
    let db = Db::open(dir.path().join("relay.sqlite")).unwrap();
    timeout(Duration::from_secs(12), async {
        loop {
            let item: Option<(Vec<u8>, Vec<u8>)> = db
                .query_row(
                    "SELECT point,sealed FROM join_checkpoint WHERE scope=?",
                    [stream.scope.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap();
            if let Some((raw, sealed)) = item {
                let point: Point = serde_json::from_slice(&raw).unwrap();
                if point.revision == revision && point.seq == target {
                    return (point, sealed);
                }
            }
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
    })
    .await
    .expect("Missing client checkpoint")
}

async fn fill(client: &Client) {
    client
        .edit_batch(|_, add| {
            for _ in 0..INTERVAL {
                add(page());
            }
            Ok(())
        })
        .unwrap();
    until(client, |s| s.applied == INTERVAL && s.pending == 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sealed_checkpoints_republish_after_removal_even_without_a_new_edit() {
    let (dir, owner) = setup().await;
    let lost = owner.add(&dir).await;
    lost.client.set_online(false);
    until(&lost.client, |s| s.connection == Connection::Offline).await;
    fill(&owner.client).await;
    let stream = owner.profile.binding.stream;
    let zero = Revision::default();
    let (point, body) = stored(&dir, stream, INTERVAL, zero).await;
    assert_eq!(point.author, owner.id());
    assert_eq!(point.op, owner.client.snapshot().last_edit.unwrap());
    assert!(body.len() > CHUNK);
    assert!(
        !body
            .windows(b"control.test".len())
            .any(|x| x == b"control.test")
    );
    let revision = owner.client.remove_device(lost.id(), zero).await.unwrap();
    let (new, wrapped) = stored(&dir, stream, INTERVAL, revision).await;
    assert_eq!(new.op, point.op);
    assert!(wrapped.len() > body.len());
    let fresh = owner.add(&dir).await;
    assert_eq!(fresh.client.snapshot().model, owner.client.snapshot().model);
    assert_eq!(
        journal(&dir.path().join(fresh.id().to_string())),
        (INTERVAL, 1)
    );
    let relay = Log::open(&dir.path().join("relay.sqlite")).unwrap();
    assert_eq!(relay.follow(owner.id(), stream, 0).unwrap(), Ok(INTERVAL));
    assert_eq!(
        relay.follow(lost.id(), stream, 0).unwrap(),
        Err(Stop::Access)
    );
}

// The phone joins through a loopback link that holds back part of the
// checkpoint body. After `seen` edits it is a returning device, and it
// also brings back an edit that it made while offline.
async fn held_download(seen: u64, stall: bool) {
    use tokio::{
        io::{AsyncReadExt, copy, copy_bidirectional},
        net::TcpStream,
        time::sleep,
    };

    let (dir, owner) = setup().await;
    let stream = owner.profile.binding.stream;
    let (mut invite, mut next) = owner.invite().await;
    next.advance().await.unwrap();
    invite.advance(&owner.profile).await.unwrap();
    let mut profile = next.finish().unwrap();
    let relay = profile
        .endpoint
        .strip_prefix("ws://")
        .unwrap()
        .strip_suffix("/v1/live")
        .unwrap()
        .to_owned();
    let link = TcpListener::bind("127.0.0.1:0").await.unwrap();
    profile.endpoint = format!("ws://{}/v1/live", link.local_addr().unwrap());
    let path = dir.path().join(profile.binding.device.to_string());
    let phone = Client::start_borrowed(&path, &profile, false).unwrap();
    phone
        .enable_personal(&profile, Some(next.history().unwrap()))
        .unwrap();
    let accept = || async {
        timeout(Duration::from_secs(5), link.accept())
            .await
            .unwrap()
            .unwrap()
            .0
    };
    // Keep both real endpoints. A piped connection runs at full speed.
    let pipe = |mut near: TcpStream| {
        let relay = relay.clone();
        tokio::spawn(async move {
            let mut far = TcpStream::connect(&relay).await.unwrap();
            copy_bidirectional(&mut near, &mut far).await
        })
    };

    let local = u64::from(seen > 0);
    if seen > 0 {
        for _ in 0..seen {
            owner.client.edit(page()).unwrap();
        }
        phone.set_online(true);
        pipe(accept().await);
        until(&phone, |s| {
            s.connection == Connection::Connected && s.applied == seen
        })
        .await;
        phone.set_online(false);
        until(&phone, |s| s.connection == Connection::Offline).await;
        phone.edit(page()).unwrap();
    }
    // Every tab is visited once. The relay offers a returning device a
    // checkpoint only if it is smaller than the edits it replaces, and a
    // visit adds an edit to the log without adding a row to the snapshot.
    owner
        .client
        .edit_batch(|_, add| {
            for _ in 0..INTERVAL / 2 {
                let id = Id::new_v4();
                let prior = add(Command::Open {
                    id,
                    at: Placement::end(HOME),
                    title: "Control".into(),
                    url: "https://control.test/".into(),
                });
                add(Command::Navigate {
                    id,
                    prior,
                    url: "https://control.test/visited".into(),
                });
            }
            Ok(())
        })
        .unwrap();
    let cut = seen + INTERVAL;
    until(&owner.client, |s| s.applied == cut && s.pending == 0).await;
    let (_, sealed) = stored(&dir, stream, cut, Revision::default()).await;
    assert!(sealed.len() > CHUNK * 2);
    owner.client.edit(page()).unwrap();
    until(&owner.client, |s| s.applied == cut + 1).await;

    // The live connection comes first. Hold part of the second,
    // short-lived connection in flight.
    phone.set_online(true);
    pipe(accept().await);
    let (mut sender, mut phone_side) = accept().await.into_split();
    let (mut relay_side, mut receiver) = TcpStream::connect(&relay).await.unwrap().into_split();
    tokio::spawn(async move { copy(&mut sender, &mut receiver).await });
    // The first half-chunk includes the handshake and part of the body.
    // Wait long enough for the checkpoint offer on the live socket to go
    // stale, then finish the first chunk. Only it can show fresh progress.
    for size in [CHUNK / 2, CHUNK] {
        let bytes = timeout(
            Duration::from_secs(5),
            copy(&mut (&mut relay_side).take(size as u64), &mut phone_side),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(bytes, size as u64);
        let pause = if size == CHUNK { 200 } else { 1150 };
        sleep(Duration::from_millis(pause)).await;
    }
    for _ in 0..2 {
        assert_eq!(phone.snapshot().connection, Connection::Connecting);
        phone.resume_sync();
        assert!(
            timeout(Duration::from_millis(120), link.accept())
                .await
                .is_err(),
            "unexpected redial during the transfer"
        );
    }
    // A peer keeps editing while the rest of the body is in flight.
    owner.client.edit(page()).unwrap();
    if stall {
        // Nothing more arrives on the held socket, as on a dead route.
        // Silence alone starts no redial. Once the last chunk is older
        // than the catch-up window, returning to the app does. The new
        // live and checkpoint connections then run at full speed.
        assert!(
            timeout(Duration::from_millis(1100), link.accept())
                .await
                .is_err(),
            "redial before returning to the app"
        );
        phone.resume_sync();
        for _ in 0..2 {
            pipe(accept().await);
        }
    } else {
        tokio::spawn(async move { copy(&mut relay_side, &mut phone_side).await });
    }
    let end = cut + 2 + local;
    until(&phone, |s| {
        s.connection == Connection::Connected && s.applied == end && s.pending == 0
    })
    .await;
    until(&owner.client, |s| s.applied == end).await;
    // A replay would have stored the whole gap. The journal has only what
    // the phone had before, the checkpoint's last edit and the later ones.
    let first = if seen == 0 { cut } else { 1 };
    assert_eq!(journal(&path), (first, seen + 3 + local));
    assert_eq!(phone.snapshot().conflicts, 0);
    assert_eq!(phone.snapshot().model, owner.client.snapshot().model);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_to_the_app_keeps_an_advancing_checkpoint_download() {
    held_download(0, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_to_the_app_keeps_an_advancing_resume_with_an_offline_edit() {
    held_download(1, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_to_the_app_redials_a_stalled_checkpoint_resume() {
    held_download(1, true).await;
}

// The device omits the prefix, but always retains the real overlapping
// entry for rollback detection.
pub(super) fn journal(path: &std::path::Path) -> (u64, u64) {
    Db::open(path)
        .unwrap()
        .query_row("SELECT min(seq),count(seq) FROM journal", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn newly_linked_device_replays_the_tail_and_reopens_with_its_own_edits() {
    let (dir, owner) = setup().await;
    fill(&owner.client).await;
    stored(
        &dir,
        owner.profile.binding.stream,
        INTERVAL,
        Revision::default(),
    )
    .await;
    for _ in 0..3 {
        owner.client.edit(page()).unwrap();
    }
    until(&owner.client, |s| s.applied == INTERVAL + 3).await;
    let phone = owner.add(&dir).await;
    let path = dir.path().join(phone.id().to_string());
    assert_eq!(phone.client.snapshot().model, owner.client.snapshot().model);
    assert_eq!(journal(&path), (INTERVAL, 4));
    phone.client.lock().unwrap();
    owner.client.edit(page()).unwrap();
    until(&phone.client, |s| s.received == INTERVAL + 4).await;
    assert!(phone.client.snapshot().model.is_none());
    assert_eq!(phone.client.snapshot().applied, INTERVAL + 3);
    phone
        .client
        .unlock(Key::decode(&phone.profile.key).unwrap())
        .unwrap();
    phone.client.edit(page()).unwrap();
    until(&phone.client, |s| s.applied == INTERVAL + 5).await;
    until(&owner.client, |s| s.applied == INTERVAL + 5).await;
    phone.client.checkpoint().unwrap();
    drop(phone.client);
    let reopened = Client::start_borrowed(&path, &phone.profile, false).unwrap();
    reopened.enable_personal(&phone.profile, None).unwrap();
    reopened.set_online(true);
    until(&reopened, |s| s.connection == Connection::Connected).await;
    assert_eq!(reopened.snapshot().model, owner.client.snapshot().model);
    assert_eq!(journal(&path), (INTERVAL, 6));
    assert_eq!(
        journal(&dir.path().join(owner.id().to_string())),
        (1, INTERVAL + 5)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unauthenticated_copy_falls_back_to_the_complete_log() {
    let (dir, owner) = setup().await;
    fill(&owner.client).await;
    let (_, mut sealed) = stored(
        &dir,
        owner.profile.binding.stream,
        INTERVAL,
        Revision::default(),
    )
    .await;
    sealed[CHUNK] = if sealed[CHUNK] == b'x' { b'y' } else { b'x' };
    Db::open(dir.path().join("relay.sqlite"))
        .unwrap()
        .execute("UPDATE join_checkpoint SET sealed=?", [sealed])
        .unwrap();
    let phone = owner.add(&dir).await;
    assert_eq!(phone.client.snapshot().model, owner.client.snapshot().model);
    assert_eq!(
        journal(&dir.path().join(phone.id().to_string())),
        (1, INTERVAL)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_offline_edit_forces_replay_even_with_a_checkpoint_available() {
    let (dir, owner) = setup().await;
    fill(&owner.client).await;
    stored(
        &dir,
        owner.profile.binding.stream,
        INTERVAL,
        Revision::default(),
    )
    .await;
    let (mut invite, mut joining) = owner.invite().await;
    joining.advance().await.unwrap();
    invite.advance(&owner.profile).await.unwrap();
    let profile = joining.finish().unwrap();
    let path = dir.path().join("offline");
    let client = Client::start_borrowed(&path, &profile, false).unwrap();
    client
        .enable_personal(&profile, Some(joining.history().unwrap()))
        .unwrap();
    client.edit(page()).unwrap();
    client.set_online(true);
    until(&owner.client, |s| s.applied == INTERVAL + 1).await;
    until(&client, |s| s.applied == INTERVAL + 1 && s.pending == 0).await;
    assert_eq!(journal(&path), (1, INTERVAL + 1));
    assert_eq!(client.snapshot().model, owner.client.snapshot().model);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn isolated_space_uses_its_own_key_and_a_locked_receiver_only_takes_envelopes() {
    let (dir, owner) = setup().await;
    let stream = Stream {
        server: owner.profile.binding.stream.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let key = Key::generate().encode();
    let a = owner.child(&dir, stream, &key).await;
    fill(&a).await;
    stored(&dir, stream, INTERVAL, Revision::default()).await;
    let phone = owner.add(&dir).await;
    let child = phone.child(&dir, stream, &key).await;
    assert_eq!(child.snapshot().model, a.snapshot().model);
    assert_eq!(
        journal(&dir.path().join(format!("child-{}", phone.id()))),
        (INTERVAL, 1)
    );
    assert_eq!(phone.client.snapshot().received, 0);
    let third = owner.add(&dir).await;
    let path = dir.path().join("locked");
    let init = Client::start_space(
        &path,
        third.profile.credential(),
        stream,
        Key::decode(&key).unwrap(),
        false,
    )
    .unwrap();
    drop(init);
    let locked =
        Client::resume_locked_space(&path, third.profile.credential(), stream, false).unwrap();
    locked.inherit_delivery(&third.client).unwrap();
    locked.set_online(true);
    until(&locked, |s| s.received == INTERVAL).await;
    assert!(locked.snapshot().model.is_none());
    assert_eq!(locked.snapshot().applied, 0);
    assert_eq!(journal(&path), (1, INTERVAL));
    assert!(
        locked
            .unlock(Key::decode(&third.profile.key).unwrap())
            .is_err()
    );
    locked.unlock(Key::decode(&key).unwrap()).unwrap();
    assert_eq!(locked.snapshot().model, a.snapshot().model);
}
// No server or network is needed for the periodic save. In particular
// it must neither publish offline work nor forget the pending operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_checkpoint_keeps_the_waiting_edit_out_of_the_confirmed_base() {
    let (dir, owner) = setup().await;
    fill(&owner.client).await;
    let path = dir.path().join(owner.id().to_string());
    let control = owner.client.snapshot().model.clone().unwrap();
    owner.client.set_online(false);
    until(&owner.client, |s| s.connection == Connection::Offline).await;
    let pending = owner.client.edit(page()).unwrap();
    let local = owner.client.snapshot();
    timeout(Duration::from_secs(8), async {
        let db = Db::open(&path).unwrap();
        loop {
            let at: u64 = db
                .query_row("SELECT COALESCE(MAX(seq),0) FROM checkpoint", [], |r| {
                    r.get(0)
                })
                .unwrap();
            if at == INTERVAL {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    drop(owner.client);
    let reopened = Client::start_borrowed(&path, &owner.profile, false).unwrap();
    reopened.enable_personal(&owner.profile, None).unwrap();
    let recovered = reopened.snapshot();
    assert_eq!(recovered.pending, 1);
    assert_eq!(recovered.received, INTERVAL);
    assert_eq!(recovered.last_edit, Some(pending));
    assert_eq!(recovered.model, local.model);
    assert_eq!(
        recovered.model.as_ref().unwrap().nodes.len(),
        control.nodes.len() + 1
    );
    reopened.set_online(true);
    until(&reopened, |s| s.pending == 0 && s.applied == INTERVAL + 1).await;
    assert_eq!(reopened.snapshot().model, local.model);
    assert_eq!(reopened.snapshot().conflicts, 0);
}
#[test]
fn older_peers_without_checkpoint_support_use_the_original_live_protocol() {
    use mellow_wire::{Reply, Request};
    #[derive(serde::Deserialize)]
    enum Earlier {
        Watermark { stream: Stream, head: u64 },
        FollowLinked { stream: Stream, cursor: u64 },
    }
    let stream = Stream {
        server: Id::new_v4(),
        epoch: Id::new_v4(),
        scope: Id::new_v4(),
    };
    let raw = serde_json::json!({"FollowLinked":{"stream":stream,"version":mellow_wire::VERSION,
        "parent":null, "cursor":0, "create":false, "card":"sample", "revision":Revision::default()}});
    let follow: Request = serde_json::from_value(raw.clone()).unwrap();
    assert!(matches!(
        follow,
        Request::FollowLinked {
            checkpoint: None,
            compact: None,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(follow).unwrap(), raw);
    let mut offered = raw;
    offered["FollowLinked"]["compact"] = serde_json::json!(mellow_wire::compact::VERSION);
    let Earlier::FollowLinked {
        stream: known,
        cursor: 0,
    } = serde_json::from_value(offered).unwrap()
    else {
        panic!("missing follow");
    };
    assert_eq!(known, stream);
    let old = serde_json::json!({"Watermark":{"stream":stream,"head":1091}});
    let mark: Reply = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(
        mark,
        Reply::Watermark {
            stream,
            head: 1091,
            checkpoint: None,
            frames: None,
            frame_counts: None,
            compact: None,
        }
    );
    assert_eq!(serde_json::to_value(mark).unwrap(), old);
    let current = serde_json::to_value(Reply::Watermark {
        stream,
        head: 1091,
        checkpoint: Some(1024),
        frames: Some(mellow_wire::frames::VERSION),
        frame_counts: Some(mellow_wire::frames::COUNTS),
        compact: Some(mellow_wire::compact::VERSION),
    })
    .unwrap();
    let Earlier::Watermark { stream: read, head } = serde_json::from_value(current).unwrap() else {
        panic!("missing watermark");
    };
    assert_eq!((read, head), (stream, 1091));
}
