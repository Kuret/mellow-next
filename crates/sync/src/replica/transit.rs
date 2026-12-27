use super::{
    Connection, Envelope, OptionalExtension, Replica, Result, Revision, Stream, ensure, params,
};
use crate::devices::KeyHistory;

/// Older journals, including cold locked child journals, have no delivery
/// tables. Create them atomically with the first authenticated rotating write.
const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS delivery_tip (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision TEXT NOT NULL
    ) STRICT;
    CREATE TABLE IF NOT EXISTS deliveries (op TEXT PRIMARY KEY, sealed TEXT NOT NULL) STRICT;
    CREATE TRIGGER IF NOT EXISTS forget_delivered AFTER UPDATE OF seq ON journal
        WHEN NEW.seq IS NOT NULL AND NEW.local_counter IS NOT NULL
        BEGIN DELETE FROM deliveries WHERE op=NEW.op; END;
";

pub(super) fn latest(db: &Connection) -> Result<Revision> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='delivery_tip' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    if exists
        && let Some(data) = db
            .query_row(
                "SELECT revision FROM delivery_tip WHERE singleton=1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
    {
        let revision: Revision = serde_json::from_str(&data)?;
        ensure!(revision.valid(), "Invalid saved delivery version.");
        return Ok(revision);
    }
    Ok(Revision::default())
}

pub(super) fn record(tx: &Connection, revision: Revision) -> Result<()> {
    tx.execute_batch(TABLES)?;
    tx.execute(
        "INSERT OR REPLACE INTO delivery_tip VALUES(1,?)",
        [serde_json::to_string(&revision)?],
    )?;
    Ok(())
}

impl Replica {
    /// Retrying an operation within a revision must repeat its exact bytes.
    /// After a rotation, replay removes anything the server already committed
    /// before the remaining edits are wrapped with the latest key.
    pub(crate) fn for_delivery(
        &mut self,
        counter: u64,
        limit: i64,
        personal: Option<(Stream, &KeyHistory)>,
    ) -> Result<Vec<Envelope>> {
        let mut pending = self.pending_after(counter, limit)?;
        if pending.is_empty() {
            return Ok(pending);
        }
        let Some((stream, keys)) = personal else {
            ensure!(self.delivery.number == 0, "Missing delivery keys.");
            return Ok(pending);
        };
        let revision = keys.revision();
        ensure!(
            revision.number >= self.delivery.number,
            "Missing delivery revision."
        );
        if revision.number == 0 {
            return Ok(pending);
        }
        let tx = self.db.transaction()?;
        if self.delivery.number == 0 {
            tx.execute_batch(TABLES)?
        }
        for item in &mut pending {
            let op = item.header.op.to_string();
            let saved: Option<String> = tx
                .query_row("SELECT sealed FROM deliveries WHERE op=?", [&op], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(sealed) = saved {
                let mut checked = Envelope {
                    header: item.header,
                    sealed: sealed.clone(),
                };
                let stored = keys
                    .unwrap_delivery(stream, &mut checked, Revision::default())
                    .map_err(|_| anyhow::anyhow!("Invalid pending delivery."))?;
                ensure!(
                    checked == *item && stored.number > 0,
                    "Changed pending delivery."
                );
                if stored == revision {
                    item.sealed = sealed;
                    continue;
                }
            }
            item.sealed = keys.wrap(stream, item)?;
            tx.execute(
                "INSERT OR REPLACE INTO deliveries VALUES(?,?)",
                params![op, item.sealed],
            )?;
        }
        tx.commit()?;
        Ok(pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Binding, Key};
    use mellow_model::Command;
    use mellow_wire::{Entry, Id};

    #[test]
    fn pending_delivery_survives_restart_until_rotation_or_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("offline");
        let account = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let binding = Binding {
            device: Id::new_v4(),
            stream: account,
        };
        let secret = Key::generate().encode();
        let mut first = Replica::open(&path, binding, Key::decode(&secret).unwrap()).unwrap();
        let inner = first
            .local(Command::CreateSpace {
                id: Id::new_v4(),
                name: "unpublished".into(),
            })
            .unwrap();
        let keys = KeyHistory::default().next().unwrap();
        let data = first.for_delivery(0, 32, Some((account, &keys))).unwrap();
        assert_ne!(data[0], inner);
        drop(first);
        let mut after = Replica::open_locked(&path, binding).unwrap();
        assert!(
            after
                .for_delivery(0, 32, Some((account, &keys)))
                .unwrap()
                .is_empty()
        );
        after.unlock(Key::decode(&secret).unwrap()).unwrap();
        assert_eq!(
            after.for_delivery(0, 32, Some((account, &keys))).unwrap(),
            data
        );
        let next = keys.next().unwrap();
        let changed = after.for_delivery(0, 32, Some((account, &next))).unwrap();
        assert_ne!(changed, data);
        assert_eq!(after.pending().unwrap(), vec![inner.clone()]);
        after
            .receive_delivered(
                &[Entry {
                    seq: 1,
                    envelope: inner,
                }],
                next.revision(),
            )
            .unwrap();
        let cached: usize = after
            .db
            .query_row("SELECT count(*) FROM deliveries", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cached, 0);
        drop(after);
        assert_eq!(
            Replica::open_locked(&path, binding).unwrap().delivery,
            next.revision()
        );
    }
}
