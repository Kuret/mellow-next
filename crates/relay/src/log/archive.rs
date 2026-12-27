//! Local, offline access to a single verified personal snapshot. An archive
//! has no network routes, cannot be passed to router(), and holds no keys.
use super::{Connection, Entry, Log, OptionalExtension, Snapshot, Stream, devices, params, setup};
use anyhow::{Context, Result, ensure};
use mellow_wire::{
    Id, Seq,
    devices::{MAX_PACKAGE, Package},
    link::{Credential, Ticket},
    recovery::MAX_RECORD,
};
use std::path::Path;

pub struct Archive<'a> {
    db: &'a Connection,
    account: Stream,
    slot: Id,
    proof: Credential,
    sealed: String,
    info: Snapshot,
}

impl Archive<'_> {
    pub fn read<T>(
        path: &Path,
        ticket: Ticket,
        inspect: impl FnOnce(&Archive<'_>) -> Result<T>,
    ) -> Result<T> {
        Log::inspect_backup(path, |db, info| {
            let account = ticket.stream;
            ensure!(
                setup::personal(db, info.server)? == Some(account),
                "This code belongs to a different relay or backup."
            );
            ensure!(
                db.query_row("SELECT COUNT(*) FROM streams", [], |r| r.get::<_, u64>(0))?
                    == 1 + db.query_row(
                        "SELECT COUNT(*) FROM scopes WHERE parent=?",
                        [account.scope.to_string()],
                        |r| r.get::<_, u64>(0)
                    )?,
                "The backup contains unrelated streams."
            );
            let (id, proof, sealed) = db.query_row(
                "SELECT r.slot,r.proof,r.sealed
                 FROM recovery r JOIN admissions a ON a.device=r.slot JOIN devices d ON d.device=r.slot
                 WHERE a.permit=? AND a.scope=? AND a.epoch=? AND a.retired=0 AND d.revoked=0
                   AND r.activated IS NULL AND length(CAST(r.sealed AS BLOB)) BETWEEN 1 AND ?",
                params![ticket.permit, account.scope.to_string(), account.epoch.to_string(), MAX_RECORD],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?))
            ).optional()?.context("The recovery code was not active in this backup.")?;
            let slot: Id = id.parse()?;
            ensure!(!slot.is_nil(), "Invalid recovery record.");
            inspect(&Archive {
                db,
                account,
                slot,
                proof,
                sealed,
                info,
            })
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.info
    }

    pub fn sealed(&self) -> &str {
        &self.sealed
    }

    pub fn package(&self, slot: Id, proof: Credential) -> Result<Option<Package>> {
        ensure!(
            slot == self.slot && proof == self.proof,
            "The recovery record does not match."
        );
        let package = devices::current(self.db)?;
        if let Some(keys) = &package {
            ensure!(
                devices::bounded(&keys.sealed, MAX_PACKAGE),
                "Invalid key package."
            );
        }
        Ok(package)
    }

    /// The caller must open the envelopes and check the replayed state. Never
    /// create a missing child or accept a directory entry for another epoch.
    pub fn visit(
        &self,
        stream: Stream,
        mut consume: impl FnMut(Entry) -> Result<()>,
    ) -> Result<Seq> {
        ensure!(stream.server == self.account.server, "Wrong relay.");
        let head: Seq = self
            .db
            .query_row(
                "SELECT s.head FROM streams s WHERE s.scope=?1 AND s.epoch=?2 AND
            ((s.scope=?3 AND s.epoch=?4) OR EXISTS (
             SELECT 1 FROM scopes c WHERE c.child=s.scope AND c.parent=?3 AND c.parent_epoch=?4))",
                params![
                    stream.scope.to_string(),
                    stream.epoch.to_string(),
                    self.account.scope.to_string(),
                    self.account.epoch.to_string()
                ],
                |r| r.get(0),
            )
            .optional()?
            .context("The backup is missing a Space or its epoch has changed.")?;
        let mut query = self
            .db
            .prepare("SELECT seq,envelope FROM log WHERE scope=? ORDER BY seq")?;
        let mut rows = query.query([stream.scope.to_string()])?;
        let mut seen = 0;
        while let Some(row) = rows.next()? {
            let entry = Entry {
                seq: row.get(0)?,
                envelope: serde_json::from_slice(row.get_ref(1)?.as_blob()?)?,
            };
            seen += 1;
            ensure!(
                entry.seq == seen && entry.envelope.header.stream == stream,
                "Backup log changed during replay."
            );
            consume(entry)?;
        }
        ensure!(seen == head, "Incomplete replay.");
        Ok(head)
    }
}
