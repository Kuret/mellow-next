//! An offline reader keeps its journal, including every local counter.
//! A verified checkpoint can bridge an interval of other devices' edits.
//! Keep both real endpoints so opening the journal can distinguish a
//! deliberate jump from missing rows. Nothing rewrites a pending edit.
use super::{Binding, Connection, Entry, Id, Key, Replica, Revision, Seq, check_header};
use anyhow::{Result, ensure};
use mellow_wire::checkpoint::{INTERVAL, RESUME};

fn present(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='resume_span' AND type='table')",
        [],
        |row| row.get(0),
    )?)
}

// Check the journal shape even on a locked start. Every omitted position
// must belong to exactly one recorded interval, with no overlapping row.
pub(super) fn skipped(db: &Connection, origin: Seq, applied: Seq) -> Result<Seq> {
    if !present(db)? {
        return Ok(0);
    }
    let mut query = db.prepare(
        "SELECT start,finish,
         EXISTS(SELECT 1 FROM journal WHERE seq=start),
         EXISTS(SELECT 1 FROM journal WHERE seq=finish AND local_counter IS NULL),
         EXISTS(SELECT 1 FROM journal WHERE seq>start AND seq<finish)
         FROM resume_span ORDER BY start",
    )?;
    let mut rows = query.query([])?;
    let mut through = origin.max(1);
    let mut skipped = 0;
    while let Some(row) = rows.next()? {
        let start: Seq = row.get(0)?;
        let finish: Seq = row.get(1)?;
        ensure!(
            start >= through
                && finish >= start.saturating_add(INTERVAL)
                && finish <= applied
                && row.get::<_, bool>(2)?
                && row.get::<_, bool>(3)?
                && !row.get::<_, bool>(4)?,
            "The local checkpoint interval is incomplete."
        );
        skipped += finish - start - 1;
        through = finish;
    }
    Ok(skipped)
}

pub(super) fn context<'a>(
    binding: Binding,
    start: &'a Entry,
    finish: &'a Entry,
) -> impl serde::Serialize + 'a {
    ("resume-span", RESUME, binding, start, finish)
}

impl Replica {
    pub(super) fn verify_spans(&self, key: &Key, cursor: Seq, last_edit: Option<Id>) -> Result<()> {
        if !present(&self.db)? {
            return Ok(());
        }
        let mut query = self.db.prepare(
            "SELECT s.start,s.finish,s.proof,a.op,a.envelope,b.op,b.envelope
             FROM resume_span s
             LEFT JOIN journal a ON a.seq=s.start
             LEFT JOIN journal b ON b.seq=s.finish ORDER BY s.start",
        )?;
        let mut previous = Revision::default();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let read = |slot: usize, index: usize| -> Result<Entry> {
                let seq = row.get(slot)?;
                let op: String = row.get(index)?;
                let bytes: Vec<u8> = row.get(index + 1)?;
                let envelope: super::Envelope = serde_json::from_slice(&bytes)?;
                check_header(&envelope.header, self.binding)?;
                ensure!(op == envelope.header.op.to_string());
                Ok(Entry { seq, envelope })
            };
            let start = read(0, 3)?;
            let finish = read(1, 5)?;
            let tip = finish.envelope.header;
            let proof: String = row.get(2)?;
            let revision: Revision = key.open(context(self.binding, &start, &finish), &proof)?;
            ensure!(
                tip.author != self.binding.device
                    && finish.seq <= cursor
                    && (finish.seq < cursor || last_edit == Some(tip.op))
                    && revision.valid()
                    && (previous == revision || previous.number < revision.number)
                    && (revision == self.delivery || revision.number < self.delivery.number),
                "The local checkpoint does not match the journal."
            );
            previous = revision;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::Base;
    use mellow_model::Command;
    use mellow_wire::{Envelope, Header, Stream};
    use rusqlite::params;

    #[test]
    fn only_a_proven_interval_can_bridge_a_hole_between_two_real_entries() -> Result<()> {
        let binding = Binding {
            stream: Stream {
                server: Id::new_v4(),
                epoch: Id::new_v4(),
                scope: Id::new_v4(),
            },
            device: Id::new_v4(),
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("offline");
        let secret = Key::generate().encode();
        let key = Key::decode(&secret)?;
        let open = || Replica::open(&path, binding, Key::decode(&secret)?);
        let mut replica = open()?;
        let start = Entry {
            seq: 1,
            envelope: replica.local(Command::NewSpace { id: Id::new_v4() })?,
        };
        replica.receive(start.clone())?;
        let header = Header {
            author: Id::new_v4(),
            stream: binding.stream,
            version: mellow_wire::VERSION,
            counter: INTERVAL,
            op: Id::new_v4(),
        };
        let command = Command::NewSpace { id: Id::new_v4() };
        let finish = Entry {
            seq: 1 + INTERVAL,
            envelope: Envelope {
                header,
                sealed: key.seal(("command", header), &command)?,
            },
        };
        let mut base: Base = replica.state.as_ref().unwrap().base.clone();
        base.apply(header, command, binding.device);
        let sealed = base.seal(&key, binding, finish.seq)?;
        let proof = key.seal(context(binding, &start, &finish), &Revision::default())?;
        let db = &replica.db;
        db.execute(
            "INSERT INTO journal(seq,op,envelope) VALUES(?,?,?)",
            params![
                finish.seq,
                header.op.to_string(),
                serde_json::to_vec(&finish.envelope)?
            ],
        )?;
        db.execute("UPDATE identity SET received=?1,applied=?1", [finish.seq])?;
        db.execute(
            "INSERT INTO checkpoint VALUES(1,?,?)",
            params![finish.seq, sealed],
        )?;
        assert!(open().is_err());
        db.execute_batch(include_str!("span.sql"))?;
        db.execute(
            "INSERT INTO resume_span VALUES(1,?,?)",
            params![finish.seq, proof],
        )?;
        assert_eq!(open()?.view(), Some(base.model.as_ref()));
        let mut locked = Replica::open_locked(&path, binding)?;
        locked.unlock(Key::decode(&secret)?)?;
        drop(locked);
        // A forged proof or changed older envelope must still fail after
        // a more recent local checkpoint supersedes this checkpoint.
        let mut live = open()?;
        let last = live.local(Command::NewSpace { id: Id::new_v4() })?;
        live.receive(Entry {
            seq: finish.seq + 1,
            envelope: last,
        })?;
        live.checkpoint()?;
        drop(live);
        assert!(open().is_ok());
        db.execute("UPDATE resume_span SET proof='changed'", [])?;
        assert!(open().is_err());
        db.execute("UPDATE resume_span SET proof=?", [proof])?;
        assert!(open().is_ok());
        db.execute(
            "UPDATE journal SET envelope=? WHERE seq=1",
            [serde_json::to_vec(&finish.envelope)?],
        )?;
        assert!(open().is_err());
        db.execute(
            "UPDATE journal SET envelope=? WHERE seq=1",
            [serde_json::to_vec(&start.envelope)?],
        )?;
        assert!(open().is_ok());
        db.execute("DELETE FROM checkpoint", [])?;
        assert!(open().is_err());
        db.execute("DELETE FROM resume_span", [])?;
        assert!(Replica::open_locked(&path, binding).is_err());
        Ok(())
    }
}
