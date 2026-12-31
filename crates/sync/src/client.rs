use crate::{Binding, Key, Replica, transport};
use anyhow::{Context, Result};
use mellow_model::{Command, Id, Model};
use mellow_wire::{Entry, Seq, Stop, Stream};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Arc, LockResult, Mutex, MutexGuard, OnceLock},
    time::{Instant, SystemTime},
};
use tokio::{sync::watch, task::JoinHandle};
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
pub struct Profile {
    pub endpoint: String,
    pub token: String,
    pub binding: Binding,
    pub key: String,
}

impl Profile {
    /// Network authentication only. A child stream never receives the
    /// parent's vault key.
    pub fn credential(&self) -> Self {
        Self {
            binding: self.binding,
            endpoint: self.endpoint.clone(),
            token: self.token.clone(),
            key: String::new(),
        }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.token.zeroize();
        self.key.zeroize();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Connection {
    Connecting,
    Connected,
    Offline,
    Retrying,
    Paused(Stop),
}

#[derive(Clone)]
pub struct Snapshot {
    pub model: Option<Arc<Model>>,
    pub connection: Connection,
    /// The model contains replayed entries but the relay hasn't confirmed
    /// the head yet. Keep the sidebar current without loading intermediate
    /// addresses, even if an interrupted transfer takes several connections.
    pub replaying: bool,
    /// Replay stopped inside a previously locked journal. Reconnecting
    /// cannot safely advance the cursor until that edit is understood.
    pub held: Option<Stop>,
    pub pending: usize,
    pub conflicts: usize,
    pub received: Seq,
    pub applied: Seq,
    pub last_edit: Option<Id>,
    pub changed_at: Instant,
}

impl Snapshot {
    fn new(db: &Replica, connection: Connection) -> Result<Self> {
        Ok(Self {
            model: db.snapshot(),
            replaying: false,
            connection: db.held.map_or(connection, Connection::Paused),
            held: db.held,
            pending: db.pending_count()?,
            conflicts: db.lost().map_or(0, |v| v.len()),
            received: db.received(),
            applied: db.applied(),
            last_edit: db.last_edit(),
            changed_at: Instant::now(),
        })
    }
}

pub(crate) struct Database {
    next: Mutex<()>,
    replica: Mutex<Replica>,
}

impl Database {
    // Let one waiter reserve the next turn. Dropping and immediately
    // reacquiring a std Mutex can otherwise starve a queued sidebar edit
    // over hundreds of consecutive history search slices. The reservation
    // ends on acquisition, before any work on the replica runs.
    pub fn lock(&self) -> LockResult<MutexGuard<'_, Replica>> {
        let _turn = self.next.lock().unwrap_or_else(|e| e.into_inner());
        self.replica.lock()
    }
}

pub(crate) struct Shared {
    pub visits: crate::visits::Signal,
    pub monitor: crate::health::Monitor,
    pub frames: crate::frames::Monitor,
    pub continuity: OnceLock<crate::continuity::Continuity>,
    pub parent: Option<Stream>,
    pub account: OnceLock<Arc<crate::devices::Account>>,
    pub db: Database,
    pub snapshot_work: Mutex<()>,
    pub view: watch::Sender<Arc<Snapshot>>,
    pub outgoing: watch::Sender<u64>,
    pub route: watch::Sender<()>,
    pub resumed: watch::Sender<()>,
}

impl Shared {
    pub fn status(&self, connection: Connection) {
        if connection != Connection::Connected {
            self.frames.connected(None, None);
        }
        self.view.send_if_modified(|snap| {
            if snap.held.is_some() || snap.connection == connection {
                return false;
            }
            let view = Arc::make_mut(snap);
            view.connection = connection;
            if connection == Connection::Connected {
                view.replaying = false;
            }
            view.changed_at = Instant::now();
            true
        });
    }

    pub(crate) fn publish(&self, db: &Replica) -> Result<()> {
        let mut next = Snapshot::new(db, Connection::Offline)?;
        self.monitor.queued(next.pending);
        self.view.send_modify(move |snap| {
            next.connection = db.held.map_or(snap.connection, Connection::Paused);
            next.replaying = snap.replaying
                || (next.received > snap.received && snap.connection != Connection::Connected);
            *snap = Arc::new(next);
        });
        Ok(())
    }

    pub fn receive(&self, entries: &mut [Entry]) -> Result<(), Stop> {
        let mut db = self.db.lock().map_err(|_| Stop::Invalid)?;
        if let Some(reason) = db.held {
            return Err(reason);
        }
        let previous = db.received();
        let conflicts = db.lost().map(<[_]>::len);
        if let Some(account) = self.account.get() {
            let keys = account.history();
            let stream = self.parent.unwrap_or(db.binding().stream);
            let mut last = db.delivery;
            for entry in &mut *entries {
                let revision = keys.unwrap_delivery(stream, &mut entry.envelope, last)?;
                if entry.seq <= previous && revision != last {
                    return Err(Stop::Rollback);
                }
                last = revision;
            }
            db.receive_delivered(entries, last)
                .map_err(|e| crate::replica::decode_failure(&e))?;
        } else {
            db.receive_batch(entries)
                .map_err(|e| crate::replica::decode_failure(&e))?;
        }
        if previous != db.received() {
            mellow_wire::stages::applied(entries, previous);
            let last = entries
                .iter()
                .rev()
                .find(|e| e.seq == db.received())
                .ok_or(Stop::Invalid)?;
            self.continuity()
                .remember(db.binding().stream, last.seq, last.envelope.header.op);
            // Only the author may issue a new command. Replaying a checkpoint,
            // a locked stream or an incomplete connection never triggers one.
            let ready = self.view.borrow().connection == Connection::Connected;
            let merged = conflicts
                .filter(|_| ready)
                .and_then(|before| db.merge_last_resize(before));
            self.publish(&db).map_err(|_| Stop::Invalid)?;
            if let Some(envelope) = merged {
                self.outgoing.send_replace(envelope.header.counter);
            }
        }
        Ok(())
    }
}

/// Keeps one connection alive while the shell is active. The owner calls local writes
/// on a worker thread. Observers never acquire the database lock to draw a frame.
pub struct Client {
    pub(crate) shared: Arc<Shared>,
    pub(crate) visit_task: OnceLock<JoinHandle<()>>,
    pub(crate) online: watch::Sender<bool>,
    edit_scope: watch::Sender<()>,
    task: JoinHandle<()>,
}

impl Client {
    pub fn start(path: &Path, profile: Profile) -> Result<Self> {
        Self::start_with_network(path, profile, true)
    }

    pub fn start_with_network(path: &Path, profile: Profile, enabled: bool) -> Result<Self> {
        Self::start_borrowed(path, &profile, enabled)
    }

    pub fn start_borrowed(path: &Path, profile: &Profile, enabled: bool) -> Result<Self> {
        let key = Key::decode(&profile.key)?;
        Self::connect(path, profile.credential(), enabled, None, Some(key))
    }

    /// Keep a distinct cursor, outbox, AEAD key and connection for the child.
    /// The ordinary device credential authenticates membership only.
    pub fn start_space(
        path: &Path,
        profile: Profile,
        stream: Stream,
        key: Key,
        enabled: bool,
    ) -> Result<Self> {
        Self::space_client(path, profile, stream, Some(key), enabled)
    }

    pub fn resume_locked_space(
        path: &Path,
        profile: Profile,
        stream: Stream,
        enabled: bool,
    ) -> Result<Self> {
        Self::space_client(path, profile, stream, None, enabled)
    }

    fn space_client(
        path: &Path,
        mut profile: Profile,
        stream: Stream,
        key: Option<Key>,
        enabled: bool,
    ) -> Result<Self> {
        let parent = profile.binding.stream;
        anyhow::ensure!(
            parent.server == stream.server
                && parent.scope != stream.scope
                && !stream.epoch.is_nil()
                && !stream.scope.is_nil(),
            "Invalid child stream."
        );
        profile.binding.stream = stream;
        Self::connect(path, profile, enabled, Some(parent), key)
    }

    fn connect(
        path: &Path,
        mut profile: Profile,
        enabled: bool,
        parent: Option<Stream>,
        key: Option<Key>,
    ) -> Result<Self> {
        profile.key.zeroize();
        transport::validate_endpoint(&profile.endpoint)?;
        let db = match key {
            Some(key) => Replica::open(path, profile.binding, key)?,
            None => Replica::open_locked(path, profile.binding)?,
        };
        let initial = Arc::new(Snapshot::new(
            &db,
            if enabled {
                Connection::Connecting
            } else {
                Connection::Offline
            },
        )?);
        let shared = Arc::new(Shared {
            visits: Default::default(),
            monitor: crate::health::Monitor::new(initial.pending),
            frames: crate::frames::Monitor::default(),
            continuity: OnceLock::new(),
            parent,
            account: OnceLock::new(),
            db: Database {
                next: Mutex::new(()),
                replica: Mutex::new(db),
            },
            snapshot_work: Mutex::new(()),
            view: watch::channel(initial).0,
            outgoing: watch::channel(0).0,
            route: watch::channel(()).0,
            resumed: watch::channel(()).0,
        });
        if parent.is_none() {
            shared.continuity().load(&shared.db.lock().unwrap())?;
        }
        let (online, control) = watch::channel(enabled);
        let task = tokio::runtime::Handle::try_current()
            .context("Start the client in a Tokio runtime.")?
            .spawn(transport::run(Arc::clone(&shared), profile, control));
        Ok(Self {
            shared,
            visit_task: OnceLock::new(),
            online,
            edit_scope: watch::channel(()).0,
            task,
        })
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.shared.view.subscribe()
    }
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.view.borrow().clone()
    }
    /// Called only when a live page is about to be replaced by a peer.
    pub fn settled(&self, revision: Id) -> bool {
        self.shared.db.lock().is_ok_and(|db| db.settled(revision))
    }

    pub fn network_enabled(&self) -> bool {
        *self.online.borrow()
    }
    pub fn set_online(&self, enabled: bool) {
        self.online.send_replace(enabled);
    }

    /// A path change invalidates the old TCP connection. This signal is
    /// separate from set_online so it cannot enable a paused stream.
    pub fn network_changed(&self) {
        self.shared.route.send_replace(());
    }

    /// Keep a working socket on a warm resume. A pending handshake or
    /// retry may predate sleep, so let it try the current route at once.
    pub fn resume_sync(&self) {
        match self.snapshot().connection {
            Connection::Connected if !self.health().stale_at_wake() => {
                self.shared.resumed.send_replace(())
            }
            // A replay or checkpoint that just advanced is its own probe.
            // Redialing would only repeat the handshake or the download.
            Connection::Connecting if self.shared.monitor.catching_up(SystemTime::now()) => (),
            Connection::Connected | Connection::Connecting | Connection::Retrying => {
                self.network_changed()
            }
            Connection::Offline | Connection::Paused(_) => (),
        }
    }

    // Subscribe before reading the model. Check has_changed inside the
    // edit_batch callback so lock and profile changes serialize with the write.
    pub fn edit_scope(&self) -> watch::Receiver<()> {
        self.edit_scope.subscribe()
    }

    pub fn invalidate_prepared_edits(&self) {
        let _db = self.shared.db.lock().unwrap_or_else(|e| e.into_inner());
        self.edit_scope.send_replace(());
    }

    pub fn edit(&self, command: Command) -> Result<Id> {
        self.commit(|db| db.local(command))
    }

    pub fn edit_with<T: Serialize + serde::de::DeserializeOwned + Default>(
        &self,
        slot: u32,
        prepare: impl FnOnce(&Model, &mut T) -> Result<Command>,
    ) -> Result<Id> {
        self.commit(|db| db.local_with(slot, prepare))
    }

    /// Queue dependent edits in a single transaction. Each push returns
    /// the actual operation ID for a later edit's revision check. The
    /// client still assigns every ID and sends ordinary protocol messages.
    pub fn edit_batch(
        &self,
        prepare: impl FnOnce(&Model, &mut dyn FnMut(Command) -> Id) -> Result<()>,
    ) -> Result<Id> {
        self.commit(|db| db.local_batch(prepare))
    }

    /// Only these exact tabs may be removed. Recheck the UI's review under
    /// the same writer lock that protects their local undo record.
    pub fn close_reviewed(
        &self,
        tabs: &[Id],
        review: impl FnOnce(&Model) -> Result<()>,
    ) -> Result<Id> {
        self.commit(|db| db.close_reviewed(tabs, review))
    }

    /// Capture all resulting revisions before releasing the writer lock.
    /// The last edit may be a layout change rather than the navigation the
    /// caller needs. A later snapshot could already include a peer edit.
    pub fn edit_list_with<T: Serialize + serde::de::DeserializeOwned + Default>(
        &self,
        slot: u32,
        prepare: impl FnOnce(&Model, &mut T) -> Result<Vec<Command>>,
    ) -> Result<Arc<Model>> {
        let mut committed = None;
        self.commit(|db| {
            let mut record = db.read_local(slot)?;
            let last =
                db.local_group_with(slot, |model| Ok((prepare(model, &mut record)?, record)))?;
            committed = db.snapshot();
            Ok(last)
        })?;
        committed.context("Locked.")
    }

    /// Publish once, after all commands and the local record are durable.
    pub fn edit_group_with<T: Serialize>(
        &self,
        slot: u32,
        prepare: impl FnOnce(&Model) -> Result<(Vec<Command>, T)>,
    ) -> Result<Id> {
        self.commit(|db| db.local_group_with(slot, prepare))
    }

    fn commit(
        &self,
        edit: impl FnOnce(&mut Replica) -> Result<mellow_wire::Envelope>,
    ) -> Result<Id> {
        // Waiting behind an incoming batch is part of the local save.
        let start = self.shared.frames.start_write();
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        self.commit_locked(&mut db, start, edit)
    }

    fn commit_locked(
        &self,
        db: &mut Replica,
        start: Option<(Id, Instant)>,
        edit: impl FnOnce(&mut Replica) -> Result<mellow_wire::Envelope>,
    ) -> Result<Id> {
        let envelope = edit(db)?;
        let op = envelope.header.op;
        if let Some((id, at)) = start {
            self.shared.frames.written(id, at, op);
        }
        self.shared.publish(db)?;
        self.shared.outgoing.send_replace(envelope.header.counter);
        Ok(op)
    }

    pub fn lock(&self) -> Result<()> {
        let _guard = self
            .shared
            .snapshot_work
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (mut db, poisoned) = match self.shared.db.lock() {
            Ok(guard) => (guard, false),
            Err(error) => (error.into_inner(), true),
        };
        db.lock();
        self.shared.visits.changed();
        // Locking changes no counters. Do not query SQLite to publish
        // this change. Even an unreadable journal or a poisoned writer
        // must not leave the previous unlocked view in the watch channel.
        self.shared.view.send_modify(|current| {
            self.shared.frames.stop();
            let view = Arc::make_mut(current);
            view.model = None;
            view.last_edit = None;
            view.conflicts = 0;
            view.changed_at = Instant::now();
        });
        // Publish the locked view before a new subscriber can see the next scope.
        self.edit_scope.send_replace(());
        anyhow::ensure!(!poisoned, "Storage unavailable.");
        Ok(())
    }

    pub fn unlock(&self, key: Key) -> Result<()> {
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let was_held = db.held.is_some();
        db.unlock(key)?;
        self.shared.visits.changed();
        self.shared.publish(&db)?;
        if db.held.is_some() || was_held {
            // Cancel a live receive-only connection before it can process
            // more frames for this stream. The device may stay online.
            self.online.send_modify(|_| {});
        } else {
            // A connected, previously receive-only client may now have work.
            self.shared.outgoing.send_replace(0);
        }
        Ok(())
    }

    /// Keep the vault key inside the unlocked replica. Only the key for a
    /// separate browsing partition is handed to the child replica.
    pub fn isolated_space_key(
        &self,
        id: Option<Id>,
    ) -> Result<(mellow_model::ProtectedSpace, Key)> {
        self.shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .isolated_space_key(id)
    }

    pub fn read_local<T: serde::de::DeserializeOwned + Default>(&self, slot: u32) -> Result<T> {
        self.shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .read_local(slot)
    }

    /// Review this device's rejected commands against the same snapshot
    /// as the local resolution record. Never expose the raw log to a UI.
    pub fn review_lost<T: serde::de::DeserializeOwned + Default, R>(
        &self,
        slot: u32,
        review: impl FnOnce(&Model, &[crate::LostEdit], &T) -> R,
    ) -> Result<R> {
        let db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let view = db.view().context("Locked.")?;
        let lost = db.lost().context("Locked.")?;
        Ok(review(view, lost, &db.read_local(slot)?))
    }

    /// Recheck a choice with the writer lock held. Keeping the current
    /// value only saves a local decision. Reapplying an edit commits the
    /// new command and the decision in one transaction.
    pub fn resolve_lost<T: serde::de::DeserializeOwned + Default + Serialize>(
        &self,
        slot: u32,
        resolve: impl FnOnce(&Model, &[crate::LostEdit], &mut T) -> Result<Option<Command>>,
    ) -> Result<()> {
        let start = self.shared.frames.start_write();
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let mut record = db.read_local(slot)?;
        let command = resolve(
            db.view().context("Locked.")?,
            db.lost().context("Locked.")?,
            &mut record,
        )?;
        if let Some(command) = command {
            self.commit_locked(&mut db, start, |db| {
                db.local_group_with(slot, |_| Ok((vec![command], record)))
            })?;
        } else {
            db.write_local(slot, &record)?;
        }
        Ok(())
    }

    /// Replace a complete device-only record without cloning its secrets.
    /// Callers that merge existing values must use update_local instead.
    pub fn replace_local(&self, slot: u32, value: &impl Serialize) -> Result<()> {
        self.shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .write_local(slot, value)
    }

    /// The update runs under the replica's write lock. It must not call back
    /// into the client or perform IO. No subscription or network wakeup.
    pub fn update_local<T: serde::de::DeserializeOwned + Default + Serialize>(
        &self,
        slot: u32,
        update: impl FnOnce(&mut T),
    ) -> Result<()> {
        let db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let mut value: T = db.read_local(slot)?;
        update(&mut value);
        db.write_local(slot, &value)
    }

    pub fn forget_local(&self, slots: std::ops::RangeInclusive<u32>) -> Result<()> {
        self.shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .forget_local(slots)
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .checkpoint()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(task) = self.visit_task.get() {
            task.abort();
        }
        self.task.abort();
    }
}
