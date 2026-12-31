//! An ordinary browser has one optional second subscription. It has no
//! sidebar checkpoints, device timing replies, or renderer dependencies.
use super::{
    Connection, IO, Profile, Reply, Request, Shared, VERSION, WAKE_REPLY, authenticated, send,
};
use crate::{Client, Snapshot, continuity::Check};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use mellow_wire::{Entry, Stop};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    time::{Instant, sleep, timeout_at},
};
use tokio_tungstenite::tungstenite::Message;

impl Client {
    /// Only a paired ordinary browser subscribes. A child never gets the
    /// parent's vault key, and non-browser tools need no extra connection.
    pub fn enable_visit_sync(&self, profile: &Profile) -> Result<()> {
        ensure!(self.shared.parent.is_none() && !profile.token.is_empty());
        {
            let db = self
                .shared
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
            ensure!(db.binding() == profile.binding && db.view().is_some());
        }
        let runtime = tokio::runtime::Handle::try_current()?;
        self.visit_task.get_or_init(|| {
            runtime.spawn(run(
                self.shared.clone(),
                profile.credential(),
                self.online.subscribe(),
                self.edit_scope(),
            ))
        });
        Ok(())
    }
}

fn running(view: &Snapshot) -> bool {
    view.connection == Connection::Connected && view.model.is_some() && view.held.is_none()
}

async fn run(
    shared: Arc<Shared>,
    mut profile: Profile,
    mut online: watch::Receiver<bool>,
    mut scope: watch::Receiver<()>,
) {
    let mut scene = shared.view.subscribe();
    let mut access = shared.continuity().subscribe();
    let mut route = shared.route.subscribe();
    let mut switching = shared.continuity().switching();
    let mut resume = shared.resumed.subscribe();
    let mut delay = 200;
    loop {
        shared.visits.online.store(false, Ordering::Release);
        if online.wait_for(|enabled| *enabled).await.is_err()
            || switching.wait_for(|changing| !*changing).await.is_err()
            || scene.wait_for(|view| running(view)).await.is_err()
            || access
                .wait_for(|state| matches!(state, Check::Ready))
                .await
                .is_err()
        {
            return;
        }
        let continuity = shared.continuity();
        let _active = continuity.connections.read().await;
        scope.borrow_and_update();
        if !*online.borrow()
            || *switching.borrow()
            || !running(&scene.borrow())
            || *access.borrow() != Check::Ready
        {
            continue;
        }
        if let Some(account) = shared.account.get() {
            profile.endpoint = account.endpoint();
        }
        route.borrow_and_update();
        resume.borrow_and_update();
        let probe = Notify::new();
        // Wake a connected reader in place. A handshake or a retry that
        // started before sleep can be abandoned immediately.
        let wake = async {
            while resume.changed().await.is_ok() && shared.visits.online.load(Ordering::Acquire) {
                probe.notify_one();
            }
        };
        let lost = async {
            tokio::select! {
                _ = online.changed() => (),
                _ = switching.changed() => (),
                _ = route.changed() => (),
                _ = wake => (),
                _ = scope.changed() => (),
                _ = access.wait_for(|state| *state != Check::Ready) => (),
                _ = scene.wait_for(|view| !running(view)) => (),
            }
        };
        let attempt = async {
            let account = shared.account.get();
            let known = account.map(|a| a.history().revision());
            let result = connected(&shared, &profile, &probe).await;
            if shared.visits.online.swap(false, Ordering::AcqRel) {
                delay = 200;
            }
            if let Ok(reason) = result {
                if reason == Stop::Rekey
                    && let Some((a, revision)) = account.zip(known)
                {
                    if a.refresh_after(revision).await.is_ok() {
                        return;
                    }
                } else {
                    // A broken visit log must neither publish queued addresses
                    // nor bring down ongoing tab sync. Retry on a fresh route.
                    shared.visits.paused.store(true, Ordering::Release);
                    std::future::pending::<()>().await;
                }
            }
            sleep(Duration::from_millis(delay)).await;
            delay = (delay * 2).min(10_000);
        };
        tokio::select! {
            biased;
            _ = lost => {},
            _ = attempt => {},
        }
    }
}

async fn connected(shared: &Shared, profile: &Profile, probe: &Notify) -> Result<Stop> {
    let Some(mut socket) = authenticated(&profile.endpoint, "/v1/live", &profile.token).await?
    else {
        return Ok(Stop::Access);
    };
    let db = || {
        shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))
    };
    let (stream, mut cursor) = db()?.visit_position()?;
    let parent = profile.binding.stream;
    let account = shared.account.get();
    let effective = || account.map(|a| a.history()).unwrap_or_default();
    let follow = if let Some(a) = account {
        Request::FollowLinked {
            parent: Some(parent),
            stream,
            version: VERSION,
            cursor: cursor.saturating_sub(1),
            create: cursor == 0,
            positions: vec![],
            compact: None,
            checkpoint: None,
            revision: a.history().revision(),
            card: a.card().to_owned(),
        }
    } else {
        Request::FollowSpace {
            parent,
            stream,
            version: VERSION,
            cursor: cursor.saturating_sub(1),
            create: cursor == 0,
            positions: vec![],
            compact: None,
        }
    };
    send(&mut socket, follow).await?;
    let mut reader = socket.ready_chunks(16);
    let mut overlap = cursor != 0;
    let mut ready = false;
    let mut pending = None;
    let mut pump = false;
    let mut deadline = Instant::now() + IO;
    let mut checking = false;
    loop {
        if pump && ready && pending.is_none() {
            // A partial clear must be durable before an older unsent
            // visit can be considered for the next upload.
            while db()?.sweep_visits()? {
                tokio::task::yield_now().await;
            }
            let upload = db()?.visit_upload(&effective())?;
            if let Some(item) = upload {
                pending = Some(item.header.op);
                send(reader.get_mut(), Request::Push(item)).await?;
            }
            pump = false;
        }
        let batch = tokio::select! {
            _ = probe.notified(), if ready && !checking => {
                // Use the same wake budget as the sidebar. A burst of
                // foreground notifications must not extend the deadline.
                deadline = deadline.min(Instant::now() + WAKE_REPLY);
                checking = true;
                timeout_at(deadline, send(reader.get_mut(), Request::Ping)).await??;
                continue;
            }
            _ = shared.visits.outgoing.notified(), if ready && pending.is_none() => {
                pump = true;
                continue;
            }
            data = timeout_at(deadline, reader.next()) => data?.context("Connection closed.")?,
        };
        deadline = Instant::now() + IO;
        checking = false;
        let mut group = Vec::<Entry>::new();
        for message in batch {
            let reply = match message? {
                Message::Text(body) => {
                    serde_json::from_str::<Reply>(&body).unwrap_or(Reply::Stop(Stop::Unsupported))
                }
                Message::Close(_) => bail!("Connection closed."),
                Message::Ping(_) | Message::Pong(_) => continue,
                _ => return Ok(Stop::Unsupported),
            };
            match reply {
                Reply::Entry(entry) => {
                    if entry.envelope.header.stream != stream
                        || (overlap && entry.seq != cursor)
                        || (!overlap && entry.seq != cursor + 1)
                    {
                        return Ok(Stop::Rollback);
                    }
                    overlap = false;
                    cursor = entry.seq;
                    if Some(entry.envelope.header.op) == pending {
                        pending = None;
                        pump = true;
                    }
                    group.push(entry);
                    continue;
                }
                Reply::Stop(reason) => return Ok(reason),
                Reply::Receipt { .. } => continue, // The echoed entry is the durable acknowledgement.
                Reply::Watermark {
                    stream: received,
                    head,
                    ..
                } => {
                    if overlap || received != stream || head != cursor {
                        return Ok(Stop::Rollback);
                    }
                }
                _ => return Ok(Stop::Unsupported),
            }
            if !group.is_empty() {
                if let Err(why) = apply(shared, &mut group, ready) {
                    return Ok(why);
                }
                group.clear();
            }
            if !ready {
                if db()?.visit_head(cursor)? {
                    shared.visits.changed();
                }
                shared.visits.paused.store(false, Ordering::Release);
                shared.visits.online.store(true, Ordering::Release);
                ready = true;
                pump = true;
            }
        }
        if !group.is_empty() {
            if let Err(why) = apply(shared, &mut group, ready) {
                return Ok(why);
            }
            pump = true;
        }
    }
}

fn apply(shared: &Shared, entries: &mut [Entry], ready: bool) -> Result<(), Stop> {
    let keys = shared
        .account
        .get()
        .map(|a| a.history())
        .unwrap_or_default();
    let mut db = shared.db.lock().map_err(|_| Stop::Invalid)?;
    if db.view().is_none() {
        return Err(Stop::Access);
    }
    if db.receive_visits(entries, &keys, ready)? {
        shared.visits.changed();
    }
    Ok(())
}
