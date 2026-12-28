//! A new device can start with one authenticated anchor. No other journal
//! can start later than sequence one. Any subsequent checkpoint jumps
//! must separately prove their boundaries in the local journal.
use super::{
    Binding, Connection, Envelope, Id, Key, Replica, Result, Revision, Seq, check_header, ensure,
};
use mellow_wire::checkpoint::{INTERVAL, VERSION};

pub(super) fn origin(db: &Connection) -> Result<Seq> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='join_origin' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(0);
    }
    let seq: Seq = db.query_row("SELECT seq FROM join_origin WHERE singleton=1", [], |r| {
        r.get(0)
    })?;
    ensure!(seq >= INTERVAL, "Invalid local checkpoint position.");
    Ok(seq)
}

pub(super) fn context(binding: Binding, seq: Seq, tip: &Envelope) -> impl serde::Serialize {
    ("join-origin", VERSION, binding, seq, tip)
}

impl Replica {
    pub(super) fn verify_origin(
        &self,
        key: &Key,
        cursor: Seq,
        last_edit: Option<Id>,
    ) -> Result<()> {
        if self.origin == 0 {
            return Ok(());
        }
        let (proof, raw, op): (String, Vec<u8>, String) = self.db.query_row(
            "SELECT j.proof,l.envelope,l.op FROM join_origin j JOIN journal l USING(seq)
             WHERE j.singleton=1 AND j.seq=? AND l.local_counter IS NULL",
            [self.origin],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let tip: Envelope = serde_json::from_slice(&raw)?;
        check_header(&tip.header, self.binding)?;
        let revision: Revision = key.open(context(self.binding, self.origin, &tip), &proof)?;
        ensure!(
            cursor >= self.origin
                && tip.header.author != self.binding.device
                && tip.header.op.to_string() == op
                && (cursor > self.origin || last_edit == Some(tip.header.op))
                && revision.valid()
                && (revision == self.delivery || revision.number < self.delivery.number),
            "The local checkpoint does not match the journal."
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::Base;
    use mellow_model::Command;
    use mellow_wire::{Entry, Header, Stream};
    use rusqlite::params;

    #[test]
    fn only_a_proven_join_can_omit_earlier_edits_even_after_a_newer_checkpoint() -> Result<()> {
        let binding = Binding {
            stream: Stream {
                server: Id::new_v4(),
                epoch: Id::new_v4(),
                scope: Id::new_v4(),
            },
            device: Id::new_v4(),
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("joined");
        let secret = Key::generate().encode();
        let key = Key::decode(&secret)?;
        let open = || Replica::open(&path, binding, Key::decode(&secret)?);
        let db = open()?;
        let header = Header {
            version: mellow_wire::VERSION,
            stream: binding.stream,
            author: Id::new_v4(),
            op: Id::new_v4(),
            counter: INTERVAL,
        };
        let command = Command::CreateSpace {
            id: Id::new_v4(),
            name: "Projects".into(),
        };
        let mut base = Base::default();
        base.apply(header, command.clone(), binding.device);
        let tip = Envelope {
            header,
            sealed: key.seal(("command", header), &command)?,
        };
        let proof = key.seal(context(binding, INTERVAL, &tip), &Revision::default())?;
        let sealed = key.seal(("base", mellow_wire::VERSION, binding, INTERVAL), &base)?;
        db.db.execute(
            "INSERT INTO journal(seq,op,envelope) VALUES(?,?,?)",
            params![INTERVAL, header.op.to_string(), serde_json::to_vec(&tip)?],
        )?;
        db.db
            .execute("UPDATE identity SET received=?1,applied=?1", [INTERVAL])?;
        db.db.execute(
            "INSERT INTO checkpoint VALUES(1,?,?)",
            params![INTERVAL, sealed],
        )?;
        // A normal local checkpoint alone is not evidence that the earlier
        // part of the journal was deliberately skipped.
        assert!(open().is_err());
        db.db.execute_batch(
            "CREATE TABLE join_origin(singleton INTEGER PRIMARY KEY,seq INTEGER,proof TEXT)",
        )?;
        db.db.execute(
            "INSERT INTO join_origin VALUES(1,?,?)",
            params![INTERVAL, proof],
        )?;
        drop(db);
        let mut joined = open()?;
        assert_eq!(joined.view(), Some(base.model.as_ref()));
        let mut peer = Replica::open_locked(&path, binding)?;
        peer.unlock(Key::decode(&secret)?)?;
        drop(peer);
        let edit = joined.local(Command::CreateSpace {
            id: Id::new_v4(),
            name: "Notes".into(),
        })?;
        joined.receive(Entry {
            seq: INTERVAL + 1,
            envelope: edit,
        })?;
        joined.checkpoint()?;
        assert_eq!(open()?.view(), joined.view());
        joined
            .db
            .execute("UPDATE join_origin SET proof='changed'", [])?;
        assert!(open().is_err());
        joined
            .db
            .execute("UPDATE join_origin SET proof=?", [proof])?;
        joined.db.execute("DELETE FROM checkpoint", [])?;
        assert!(open().is_err());
        joined.checkpoint()?;
        joined
            .db
            .execute("DELETE FROM journal WHERE seq=?", [INTERVAL])?;
        assert!(Replica::open_locked(&path, binding).is_err());
        Ok(())
    }
}
