//! Save a verified local base after an idle period. This also covers
//! encrypted file-based profiles without a personal account. A receiver can
//! keep writing the tail while a worker prepares the earlier immutable base.
use super::{Key, Replica, Seq, ensure, params};
use crate::client::Shared;
use anyhow::{Context, Result};
use mellow_wire::checkpoint::INTERVAL;
use std::sync::Arc;

impl Replica {
    fn saved(&self) -> Result<Seq> {
        Ok(self
            .db
            .query_row("SELECT COALESCE(MAX(seq),0) FROM checkpoint", [], |row| {
                row.get(0)
            })?)
    }

    fn put_progress(&self, key: &Arc<Key>, seq: Seq, sealed: &str) -> Result<()> {
        let state = self.state.as_ref().context("Locked.")?;
        ensure!(Arc::ptr_eq(&state.key, key) && seq <= self.applied && seq >= self.origin);
        // A newer manual checkpoint supersedes any queued save.
        self.db.execute(
            "INSERT INTO checkpoint VALUES(1,?,?) ON CONFLICT(singleton) DO
             UPDATE SET seq=excluded.seq,sealed=excluded.sealed WHERE seq<excluded.seq",
            params![seq, sealed],
        )?;
        Ok(())
    }
}

impl Shared {
    pub(crate) fn checkpoint_progress(&self) -> Result<Seq> {
        let _guard = self
            .snapshot_work
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let (key, base, binding, seq) = {
            let db = self
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
            let saved = db.saved()?;
            if db.applied < saved.saturating_add(INTERVAL) {
                return Ok(saved);
            }
            let state = db.state.as_ref().context("Locked.")?;
            (
                state.key.clone(),
                state.base.clone(),
                db.binding,
                db.applied,
            )
        };
        // Keep the worker's temporary allocations bounded even on devices
        // with long private conflict lists. Full replay is always available.
        serde_json::to_writer(super::exchange::Budget(16 * 1024 * 1024), &base)?;
        let sealed = base.seal(&key, binding, seq)?;
        self.db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .put_progress(&key, seq, &sealed)?;
        Ok(seq)
    }
}
