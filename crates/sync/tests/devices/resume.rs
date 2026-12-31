use super::checkpoint::{journal, stored};
use super::*;
use mellow_sync::recovery::{CLOSED, ClosedTab};
use mellow_wire::checkpoint::INTERVAL;
use rusqlite::Connection as Db;

fn opened(id: Id, name: &str) -> Command {
    Command::Open {
        id,
        at: Placement::end(HOME),
        title: name.to_owned(),
        url: format!("https://control.test/{name}"),
    }
}

async fn offline(client: &Client) {
    client.set_online(false);
    until(client, |s| s.connection == Connection::Offline).await;
}

async fn settled(client: &Client, seq: u64) {
    until(client, |s| s.applied == seq && s.pending == 0).await;
}

fn filler(add: &mut dyn FnMut(Command) -> Id) {
    for _ in 0..INTERVAL / 2 {
        let id = Id::new_v4();
        add(opened(id, "not-seen"));
        add(Command::close(id));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_author_keeps_local_edits_undo_and_conflicts_across_two_checkpoints() {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let me = &phone.client;
    let peer = &desktop.client;
    let file = dir.path().join(phone.id().to_string());
    let stream = phone.profile.binding.stream;
    let a = Id::new_v4();
    let b = Id::new_v4();
    let c = Id::new_v4();
    me.edit(opened(a, "first")).unwrap();
    me.edit(opened(b, "second")).unwrap();
    let initial = me.edit(opened(c, "third")).unwrap();
    settled(me, 3).await;
    settled(peer, 3).await;
    offline(me).await;
    let navigate = |path: &str| Command::Navigate {
        id: c,
        prior: initial,
        url: format!("https://control.test/{path}"),
    };
    let conflict = me.edit(navigate("phone")).unwrap();
    let unique = Id::new_v4();
    let keep = me.edit(opened(unique, "pending")).unwrap();
    me.replace_local(u32::MAX, &"private on this phone")
        .unwrap();
    peer.edit_batch(|_, add| {
        filler(add);
        add(navigate("desktop"));
        Ok(())
    })
    .unwrap();
    peer.close_reviewed(&[b, a], |_| Ok(())).unwrap();
    let cut = 3 + INTERVAL + 3;
    settled(peer, cut).await;
    stored(&dir, stream, cut, Revision::default()).await;
    peer.edit(page()).unwrap();
    settled(peer, cut + 1).await;
    me.set_online(true);
    let joined = cut + 3;
    settled(me, joined).await;
    settled(peer, joined).await;
    assert_eq!(me.snapshot().model, peer.snapshot().model);
    assert_eq!(journal(&file), (1, 7)); // three original, cut, tail, two pending
    assert_eq!(me.snapshot().conflicts, 1);
    let model = me.snapshot().model.clone().unwrap();
    assert_eq!(
        model.tab(c).unwrap().url.value,
        "https://control.test/desktop"
    );
    assert_eq!(model.tab(unique).unwrap().url.revision, keep);
    let db = Db::open(&file).unwrap();
    for op in [keep, conflict] {
        assert_eq!(db.query_row("SELECT count(*) FROM journal WHERE op=? AND seq IS NOT NULL AND local_counter IS NOT NULL",[op.to_string()],|r|r.get::<_,usize>(0)).unwrap(),1);
    }
    let closed = me.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert_eq!(closed.len(), 3);
    assert!(closed[0].displaced);
    assert!(closed[0].url.ends_with("/phone"));
    assert!(closed[1].url.ends_with("/first"));
    assert!(closed[2].url.ends_with("/second"));
    assert!(closed[1].group.is_some());
    assert_eq!(closed[1].group, closed[2].group);
    assert_eq!(closed[1].original, Some(a));
    assert_eq!(closed[2].original, Some(b));

    offline(me).await;
    peer.edit_batch(|_, add| {
        filler(add);
        Ok(())
    })
    .unwrap();
    let end = joined + INTERVAL;
    settled(peer, end).await;
    stored(&dir, stream, end, Revision::default()).await;
    me.set_online(true);
    settled(me, end).await;
    assert_eq!(me.snapshot().conflicts, 1);
    assert_eq!(journal(&file), (1, 8));
    assert_eq!(
        db.query_row("SELECT count(*) FROM resume_span", [], |row| row
            .get::<_, usize>(0))
            .unwrap(),
        2
    );
    drop(phone.client);
    let reread = Client::start_borrowed(&file, &phone.profile, false).unwrap();
    assert_eq!(reread.read_local::<Vec<ClosedTab>>(CLOSED).unwrap(), closed);
    assert_eq!(
        reread.read_local::<String>(u32::MAX).unwrap(),
        "private on this phone"
    );
    assert_eq!(reread.snapshot().model, peer.snapshot().model);
    assert_eq!(reread.snapshot().conflicts, 1);
    reread.enable_personal(&phone.profile, None).unwrap();
    reread.set_online(true);
    reread.edit(page()).unwrap();
    settled(&reread, end + 1).await;
    settled(peer, end + 1).await;
    assert_eq!(reread.snapshot().model, peer.snapshot().model);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_to_an_isolated_space_after_key_rotation_rechecks_the_overlap() {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let lost = desktop.add(&dir).await;
    let stream = Stream {
        server: desktop.profile.binding.stream.server,
        scope: Id::new_v4(),
        epoch: Id::new_v4(),
    };
    let key = Key::generate().encode();
    let a = desktop.child(&dir, stream, &key).await;
    let b = phone.child(&dir, stream, &key).await;
    let file = dir.path().join(format!("child-{}", phone.id()));
    b.edit(page()).unwrap();
    settled(&b, 1).await;
    settled(&a, 1).await;
    offline(&b).await;
    offline(&phone.client).await;
    let local = Id::new_v4();
    b.edit(opened(local, "isolated")).unwrap();
    let rotation = desktop
        .client
        .remove_device(lost.id(), Revision::default())
        .await
        .unwrap();
    until(&lost.client, |s| {
        s.connection == Connection::Paused(Stop::Access)
    })
    .await;
    a.edit_batch(|_, add| {
        filler(add);
        Ok(())
    })
    .unwrap();
    settled(&a, INTERVAL + 1).await;
    stored(&dir, stream, INTERVAL + 1, rotation).await;
    phone.client.set_online(true);
    until(&phone.client, |s| s.connection == Connection::Connected).await;
    b.set_online(true);
    settled(&b, INTERVAL + 2).await;
    settled(&a, INTERVAL + 2).await;
    assert_eq!(b.snapshot().model, a.snapshot().model);
    assert_eq!(journal(&file), (1, 3));
    assert!(a.snapshot().model.as_ref().unwrap().tab(local).is_some());
    assert!(
        desktop
            .client
            .snapshot()
            .model
            .as_ref()
            .unwrap()
            .tab(local)
            .is_none()
    );
    drop(b);
    let sealed =
        Client::resume_locked_space(&file, phone.profile.credential(), stream, false).unwrap();
    sealed.inherit_delivery(&phone.client).unwrap();
    assert!(sealed.snapshot().model.is_none());
    assert!(sealed.unlock(Key::generate()).is_err());
    sealed.unlock(Key::decode(&key).unwrap()).unwrap();
    assert_eq!(sealed.snapshot().model, a.snapshot().model);
    // A locked receiver must get only ciphertext on its next long gap.
    sealed.lock().unwrap();
    a.edit_batch(|_, add| {
        filler(add);
        Ok(())
    })
    .unwrap();
    let end = INTERVAL * 2 + 2;
    settled(&a, end).await;
    stored(&dir, stream, end, rotation).await;
    sealed.set_online(true);
    until(&sealed, |s| s.received == end).await;
    assert!(sealed.snapshot().model.is_none());
    assert_eq!(sealed.snapshot().applied, INTERVAL + 2);
    assert_eq!(journal(&file), (1, INTERVAL + 3));
    sealed.unlock(Key::decode(&key).unwrap()).unwrap();
    assert_eq!(sealed.snapshot().model, a.snapshot().model);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unknown_close_order_uses_replay_instead_of_guessing_undo() {
    replay_closes(false).await;
    replay_closes(true).await;
}

async fn replay_closes(reviewed: bool) {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let a = Id::new_v4();
    let b = Id::new_v4();
    let peer = &desktop.client;
    let me = &phone.client;
    peer.edit(opened(a, "first")).unwrap();
    peer.edit(opened(b, "second")).unwrap();
    settled(me, 2).await;
    offline(me).await;
    if reviewed {
        peer.close_reviewed(&[a, b], |_| Ok(())).unwrap();
    } else {
        peer.edit(Command::close(a)).unwrap();
        peer.edit(Command::close(b)).unwrap();
    }
    peer.edit_batch(|_, add| {
        filler(add);
        Ok(())
    })
    .unwrap();
    let end = 4 + INTERVAL;
    settled(peer, end).await;
    stored(
        &dir,
        desktop.profile.binding.stream,
        end,
        Revision::default(),
    )
    .await;
    me.set_online(true);
    settled(me, end).await;
    assert_eq!(journal(&dir.path().join(phone.id().to_string())), (1, end));
    let closed = me.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert_eq!(closed.len(), 2);
    if reviewed {
        assert!(closed[0].group.is_some());
        assert_eq!(closed[0].group, closed[1].group);
        assert!(closed[0].url.ends_with("/first"));
        assert!(closed[1].url.ends_with("/second"));
    } else {
        assert!(closed.iter().all(|tab| tab.group.is_none()));
        assert!(closed[0].url.ends_with("/second"));
        assert!(closed[1].url.ends_with("/first"));
    }
    assert_eq!(me.snapshot().model, peer.snapshot().model);

    // Normal live closes after the first watermark still enter local undo.
    until(me, |s| s.connection == Connection::Connected).await;
    let active = Id::new_v4();
    peer.edit(opened(active, "live")).unwrap();
    settled(me, end + 1).await;
    peer.edit(Command::close(active)).unwrap();
    settled(me, end + 2).await;
    let closed = me.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert_eq!(closed.len(), 3);
    assert!(closed[0].url.ends_with("/live"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changed_old_tip_still_pauses_before_installing_a_good_checkpoint() {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let me = &phone.client;
    let peer = &desktop.client;
    peer.edit(page()).unwrap();
    settled(me, 1).await;
    offline(me).await;
    let local = me.edit(page()).unwrap();
    let before = me.snapshot().model.clone();
    peer.edit_batch(|_, add| {
        filler(add);
        Ok(())
    })
    .unwrap();
    let end = 1 + INTERVAL;
    settled(peer, end).await;
    stored(
        &dir,
        desktop.profile.binding.stream,
        end,
        Revision::default(),
    )
    .await;
    let db = Db::open(dir.path().join("relay.sqlite")).unwrap();
    let raw: Vec<u8> = db
        .query_row("SELECT envelope FROM log WHERE seq=1", [], |row| row.get(0))
        .unwrap();
    let mut previous: mellow_wire::Envelope = serde_json::from_slice(&raw).unwrap();
    previous.sealed.push('a');
    db.execute(
        "UPDATE log SET envelope=? WHERE seq=1",
        [serde_json::to_vec(&previous).unwrap()],
    )
    .unwrap();
    me.set_online(true);
    until(me, |s| s.connection == Connection::Paused(Stop::Rollback)).await;
    assert_eq!(me.snapshot().model, before);
    assert_eq!(me.snapshot().received, 1);
    assert_eq!(me.snapshot().pending, 1);
    let writes: usize = db
        .query_row(
            "SELECT count(*) FROM log WHERE op=?",
            [local.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(writes, 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_expired_prefix_keeps_the_returning_devices_work() {
    let (dir, desktop) = setup().await;
    let phone = desktop.add(&dir).await;
    let me = &phone.client;
    let peer = &desktop.client;
    let file = dir.path().join(phone.id().to_string());
    me.edit(page()).unwrap();
    settled(peer, 1).await;
    peer.edit(page()).unwrap();
    settled(me, 2).await;
    settled(peer, 2).await;
    offline(me).await;
    let tab = Id::new_v4();
    let unsent = me.edit(opened(tab, "unsent")).unwrap();
    for seq in 3..=5 {
        peer.edit(page()).unwrap();
        settled(peer, seq).await;
    }

    let relay = Db::open(dir.path().join("relay.sqlite")).unwrap();
    let scope = desktop.profile.binding.stream.scope.to_string();
    // The phone's cursor is 2. Its overlap and the edit before it are gone.
    let removed = relay
        .execute("DELETE FROM log WHERE scope=? AND seq<=2", [&scope])
        .unwrap();
    assert_eq!(removed, 2);

    let outbox = || -> Vec<u8> {
        Db::open(&file)
            .unwrap()
            .query_row(
                "SELECT envelope FROM journal WHERE op=? AND seq IS NULL AND receipt IS NULL",
                [unsent.to_string()],
                |row| row.get(0),
            )
            .unwrap()
    };
    let sealed = outbox();
    let model = me.snapshot().model.clone();
    assert!(model.as_ref().unwrap().tab(tab).is_some());
    let kept = |client: &Client| {
        let now = client.snapshot();
        assert_eq!((now.received, now.applied, now.pending), (2, 2, 1));
        assert_eq!(now.model, model);
        assert_eq!(now.last_edit, Some(unsent));
        assert_eq!(outbox(), sealed);
        let sent: usize = relay
            .query_row(
                "SELECT count(*) FROM log WHERE op=?",
                [unsent.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sent, 0);
    };
    let expired = |s: &Snapshot| s.connection == Connection::Paused(Stop::Expired);
    for _ in 0..2 {
        me.set_online(true);
        until(me, expired).await;
        kept(me);
        offline(me).await;
    }

    // A device at the head only needs the row it already has.
    offline(peer).await;
    peer.set_online(true);
    until(peer, |s| s.connection == Connection::Connected).await;
    assert_eq!(peer.snapshot().applied, 5);
    peer.edit(page()).unwrap();
    settled(peer, 6).await;
    assert!(peer.snapshot().model.as_ref().unwrap().tab(tab).is_none());

    drop(phone.client);
    let reopened = Client::start_borrowed(&file, &phone.profile, false).unwrap();
    reopened.enable_personal(&phone.profile, None).unwrap();
    kept(&reopened);
    reopened.set_online(true);
    until(&reopened, expired).await;
    kept(&reopened);

    // Peer::start waits for Connected, which a new device can't reach here.
    let (mut invite, mut joining) = desktop.invite().await;
    joining.advance().await.unwrap();
    invite.advance(&desktop.profile).await.unwrap();
    let profile = joining.finish().unwrap();
    let path = dir.path().join(profile.binding.device.to_string());
    let fresh = Client::start_borrowed(&path, &profile, false).unwrap();
    fresh
        .enable_personal(&profile, Some(joining.history().unwrap()))
        .unwrap();
    let empty = fresh.snapshot().model.clone();
    fresh.set_online(true);
    until(&fresh, expired).await;
    assert_eq!(
        (fresh.snapshot().received, fresh.snapshot().applied),
        (0, 0)
    );
    assert_eq!(fresh.snapshot().model, empty);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_sync_can_be_followed_by_two_gaps_and_recovery_across_the_tail() {
    let (dir, desktop) = setup().await;
    let stream = desktop.profile.binding.stream;
    let peer = &desktop.client;
    let missed = |client: &Client| {
        client
            .edit_batch(|_, add| {
                filler(add);
                Ok(())
            })
            .unwrap()
    };
    missed(peer);
    settled(peer, INTERVAL).await;
    stored(&dir, stream, INTERVAL, Revision::default()).await;

    let phone = desktop.add(&dir).await;
    let file = dir.path().join(phone.id().to_string());
    let me = &phone.client;
    assert_eq!(journal(&file), (INTERVAL, 1));
    let tab = Id::new_v4();
    let prior = me.edit(opened(tab, "start")).unwrap();
    let first = INTERVAL + 1;
    settled(me, first).await;
    settled(peer, first).await;
    offline(me).await;

    let visit = |path: &str| Command::Navigate {
        id: tab,
        prior,
        url: format!("https://control.test/{path}"),
    };
    me.edit(visit("pending")).unwrap();
    peer.edit_batch(|_, add| {
        add(visit("winner"));
        filler(add);
        Ok(())
    })
    .unwrap();
    let checkpoint = first + INTERVAL + 1;
    settled(peer, checkpoint).await;
    stored(&dir, stream, checkpoint, Revision::default()).await;
    peer.edit(Command::close(tab)).unwrap();
    settled(peer, checkpoint + 1).await;
    me.set_online(true);
    let joined = checkpoint + 2;
    settled(me, joined).await;
    settled(peer, joined).await;
    assert_eq!(journal(&file), (INTERVAL, 5));
    assert_eq!(me.snapshot().conflicts, 1);
    let undo = me.read_local::<Vec<ClosedTab>>(CLOSED).unwrap();
    assert_eq!(undo.len(), 1);
    assert!(!undo[0].displaced);
    assert!(undo[0].url.ends_with("/pending"));

    offline(me).await;
    missed(peer);
    let last = joined + INTERVAL;
    settled(peer, last).await;
    stored(&dir, stream, last, Revision::default()).await;
    me.set_online(true);
    settled(me, last).await;
    assert_eq!(journal(&file), (INTERVAL, 6));
    me.lock().unwrap();
    drop(phone.client);

    let restored = Client::start_borrowed(&file, &phone.profile, false).unwrap();
    assert_eq!(restored.snapshot().model, peer.snapshot().model);
    assert_eq!(restored.snapshot().conflicts, 1);
    assert_eq!(restored.read_local::<Vec<ClosedTab>>(CLOSED).unwrap(), undo);
    restored.enable_personal(&phone.profile, None).unwrap();
    restored.edit(page()).unwrap();
    restored.set_online(true);
    settled(&restored, last + 1).await;
    settled(peer, last + 1).await;
    assert_eq!(restored.snapshot().model, peer.snapshot().model);
}
