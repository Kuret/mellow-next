use crate::{Binding, Key, Replica, transport};
use anyhow::{Context, Result};
use mellow_model::{Command, Id, Model};
use mellow_wire::{Entry, Seq, Stop};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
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
    pub pending: usize,
    pub conflicts: usize,
    pub received: Seq,
    pub applied: Seq,
    pub last_edit: Option<Id>,
    pub changed_at: Instant,
}

impl Snapshot {
    fn new(db: &Replica, connection: Connection, last_edit: Option<Id>) -> Result<Self> {
        Ok(Self {
            model: db.view().cloned().map(Arc::new),
            connection,
            pending: db.pending_count()?,
            conflicts: db.lost().map_or(0, |v| v.len()),
            received: db.received(),
            applied: db.applied(),
            last_edit,
            changed_at: Instant::now(),
        })
    }
}

pub(crate) struct Shared {
    pub db: Mutex<Replica>,
    pub view: watch::Sender<Arc<Snapshot>>,
    pub outgoing: watch::Sender<u64>,
}

impl Shared {
    pub fn status(&self, connection: Connection) {
        self.view.send_if_modified(|snap| {
            if snap.connection == connection {
                return false;
            }
            let view = Arc::make_mut(snap);
            view.connection = connection;
            view.changed_at = Instant::now();
            true
        });
    }

    fn publish(&self, db: &Replica, edit: Option<Id>) -> Result<()> {
        let mut next = Snapshot::new(db, Connection::Offline, edit)?;
        self.view.send_modify(move |snap| {
            next.connection = snap.connection;
            *snap = Arc::new(next);
        });
        Ok(())
    }

    pub fn receive(&self, entry: Entry) -> Result<()> {
        let op = entry.envelope.header.op;
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let previous = db.received();
        db.receive(entry)?;
        if previous != db.received() {
            self.publish(&db, Some(op))?;
        }
        Ok(())
    }
}

/// Keeps one connection alive while the shell is active. The owner calls local writes
/// on a worker thread. Observers never acquire the database lock to draw a frame.
pub struct Client {
    shared: Arc<Shared>,
    online: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Client {
    pub fn start(path: &Path, profile: Profile) -> Result<Self> {
        Self::start_with_network(path, profile, true)
    }

    pub fn start_with_network(path: &Path, mut profile: Profile, enabled: bool) -> Result<Self> {
        transport::validate_endpoint(&profile.endpoint)?;
        let db = Replica::open(path, profile.binding, Key::decode(&profile.key)?)?;
        profile.key.zeroize();
        let initial = Arc::new(Snapshot::new(&db, Connection::Connecting, None)?);
        let shared = Arc::new(Shared {
            db: Mutex::new(db),
            view: watch::channel(initial).0,
            outgoing: watch::channel(0).0,
        });
        let (online, control) = watch::channel(enabled);
        let task = tokio::runtime::Handle::try_current()
            .context("Start the client in a Tokio runtime.")?
            .spawn(transport::run(Arc::clone(&shared), profile, control));
        Ok(Self {
            shared,
            online,
            task,
        })
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.shared.view.subscribe()
    }
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.view.borrow().clone()
    }
    pub fn set_online(&self, enabled: bool) {
        self.online.send_replace(enabled);
    }

    pub fn edit(&self, command: Command) -> Result<Id> {
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let envelope = db.local(command)?;
        let op = envelope.header.op;
        self.shared.publish(&db, Some(op))?;
        self.shared.outgoing.send_replace(envelope.header.counter);
        Ok(op)
    }

    pub fn lock(&self) -> Result<()> {
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        db.lock();
        self.shared.publish(&db, None)
    }

    pub fn unlock(&self, key: Key) -> Result<()> {
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        db.unlock(key)?;
        self.shared.publish(&db, None)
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
        self.task.abort();
    }
}
