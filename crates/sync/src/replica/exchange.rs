//! Client-authored snapshots contain committed browser structure plus
//! the positions needed to check a returning device's journal.
//! The journal retains the real edit at the anchor so regular reconnections
//! can check the overlapping edit, including a cold start while locked.
mod resume;
use super::trail::Trail;
use super::{
    Base, Binding, Command, Envelope, Key, Model, Replica, Revision, Stream, bootstrap,
    check_header, transit,
};
use crate::{client::Shared, devices::KeyHistory, needs};
use anyhow::{Context, Result, ensure};
use mellow_wire::Entry;
use mellow_wire::checkpoint::{INTERVAL, MAX_BYTES, Point, VERSION, valid_length};
use resume::{Previous, Rebase};
use rusqlite::params;
use std::io::{self, Write};
use std::sync::Arc;

// Count the serialized bytes before allocating the plaintext. Allow for
// the nonce, tag, base64url and a second sealed string after key rotation.
pub(super) struct Budget(pub(super) usize);

impl Write for Budget {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(data.len())
            .ok_or(io::ErrorKind::FileTooLarge)?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn context(
    account: Stream,
    point: Point,
    delivery: Revision,
    tip: &Envelope,
) -> impl serde::Serialize {
    ("join-checkpoint", account, point, delivery, tip)
}

// Keep the model fields at the top level. Older readers ignore the
// optional trail and still use the same verified first-sync snapshot.
#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    #[serde(flatten)]
    model: Arc<Model>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trail: Option<Arc<Trail>>,
}

struct Source {
    point: Point,
    delivery: Revision,
    tip: Envelope,
    model: Arc<Model>,
    trail: Arc<Trail>,
    key: Arc<Key>,
}

impl Replica {
    fn source(&self, keys: &KeyHistory) -> Result<Source> {
        let state = self.state.as_ref().context("Locked.")?;
        ensure!(
            self.received == self.applied && self.applied >= INTERVAL && state.pending.is_empty()
        );
        let op = state.base.last_edit.context("Missing checkpoint edit.")?;
        let bytes: Vec<u8> = self.db.query_row(
            "SELECT envelope FROM journal WHERE seq=? AND op=?",
            rusqlite::params![self.applied, op.to_string()],
            |r| r.get(0),
        )?;
        let tip = serde_json::from_slice::<Envelope>(&bytes)?;
        check_header(&tip.header, self.binding)?;
        let point = Point {
            version: VERSION,
            stream: self.binding.stream,
            seq: self.applied,
            op,
            author: self.binding.device,
            revision: keys.revision(),
        };
        ensure!(point.matches(&tip) && keys.includes(self.delivery));
        Ok(Source {
            point,
            delivery: self.delivery,
            tip,
            model: state.base.model.clone(),
            trail: state.base.trail.clone(),
            key: state.key.clone(),
        })
    }
}

impl Source {
    fn seal(self, account: Stream, keys: &KeyHistory) -> Result<(Point, String)> {
        let Self {
            point,
            delivery,
            tip,
            model,
            trail,
            key,
        } = self;
        let _ = key.open::<Command>(("command", tip.header), &tip.sealed)?;
        let allowance = MAX_BYTES * 3 / 4 - 40;
        let max = if point.revision.number == 0 {
            allowance
        } else {
            (allowance - 2) * 3 / 4 - 40
        };
        let snapshot = Snapshot {
            trail: trail.covers(point.seq, tip.header, &model).then_some(trail),
            model,
        };
        let form = needs::Form::new(&snapshot.model, &snapshot);
        serde_json::to_writer(Budget(max), &form)?;
        let context = context(account, point, delivery, &tip);
        let sealed = key.seal(&context, &form)?;
        let verified: Snapshot = needs::open(&key, &context, &sealed)?;
        verified.model.validate()?;
        ensure!(
            verified.model == snapshot.model && verified.trail == snapshot.trail,
            "Checkpoint verification failed."
        );
        let body = keys.wrap_checkpoint(account, point, sealed)?;
        ensure!(valid_length(u32::try_from(body.len())?));
        Ok((point, body))
    }
}

#[cfg(test)]
impl Replica {
    pub(crate) fn reseal_for_test(
        &self,
        keys: &KeyHistory,
        body: &impl serde::Serialize,
    ) -> String {
        let source = self.source(keys).unwrap();
        let account = self.binding.stream;
        let context = context(account, source.point, source.delivery, &source.tip);
        let sealed = source.key.seal(&context, body).unwrap();
        keys.wrap_checkpoint(account, source.point, sealed).unwrap()
    }
}

impl Shared {
    pub(crate) fn seal_join(&self) -> Result<(Point, String)> {
        // Never block local edits behind serialization or encryption. Locking
        // a Space waits only for local snapshot work, never for network IO.
        let _guard = self
            .snapshot_work
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let account = self.account.get().context("Missing delivery keys.")?;
        let keys = account.history();
        let source = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .source(&keys)?;
        let stream = self.parent.unwrap_or(source.point.stream);
        source.seal(stream, &keys)
    }
}
struct Recipient {
    binding: Binding,
    key: Arc<Key>,
    previous: Option<Box<Previous>>,
}

struct Verified {
    recipient: Recipient,
    point: Point,
    delivery: Revision,
    tip: Envelope,
    base: Base,
    sealed: String,
    proof: String,
    rebase: Option<Rebase>,
}

impl Recipient {
    fn verify(
        self,
        account: Stream,
        keys: &KeyHistory,
        point: Point,
        mut tip: Envelope,
        body: String,
    ) -> Result<Verified> {
        ensure!(
            point.matches(&tip)
                && point.stream == self.binding.stream
                && point.author != self.binding.device
                && tip.header.author != self.binding.device
                && valid_length(u32::try_from(body.len())?)
        );
        check_header(&tip.header, self.binding)?;
        let delivery = keys
            .unwrap_delivery(account, &mut tip, Revision::default())
            .map_err(|_| anyhow::anyhow!("Invalid delivery record."))?;
        let _ = self
            .key
            .open::<Command>(("command", tip.header), &tip.sealed)?;
        let inner = keys.open_checkpoint(account, point, body)?;
        let Snapshot { model, trail } =
            needs::open(&self.key, context(account, point, delivery, &tip), &inner)?;
        model.validate()?;
        if let Some(trail) = &trail {
            ensure!(trail.covers(point.seq, tip.header, &model));
        }
        let mut base = Base {
            model,
            trail: trail.unwrap_or_default(),
            lost: Arc::default(),
            last_edit: Some(point.op),
        };
        let (rebase, proof) = if let Some(previous) = &self.previous {
            let finish = Entry {
                seq: point.seq,
                envelope: tip.clone(),
            };
            let (projection, proof) =
                previous.prepare(&self, point, &finish, delivery, &mut base)?;
            (Some(projection), proof)
        } else {
            ensure!(base.trail.last_for(self.binding.device).is_none());
            let proof = self
                .key
                .seal(bootstrap::context(self.binding, point.seq, &tip), &delivery)?;
            (None, proof)
        };
        // The returning peer can have a large device-only conflict list.
        // Fall back to the full log if the local base exceeds its budget.
        if self.previous.is_some() {
            serde_json::to_writer(Budget(16 * 1024 * 1024), &base)?;
        }
        let sealed = base.seal(&self.key, self.binding, point.seq)?;
        Ok(Verified {
            recipient: self,
            point,
            delivery,
            tip,
            base,
            sealed,
            proof,
            rebase,
        })
    }
}

impl Replica {
    fn new_recipient(&self) -> Result<Recipient> {
        let state = self.state.as_ref().context("Locked.")?;
        ensure!(
            self.received == 0
                && self.applied == 0
                && self.counter == 0
                && self.origin == 0
                && self.delivery == Revision::default()
                && state.pending.is_empty()
                && state.overlay.is_none()
                && state.base.last_edit.is_none()
                && state.base.lost.is_empty()
                && *state.base.model == Model::default()
        );
        Ok(Recipient {
            binding: self.binding,
            key: state.key.clone(),
            previous: None,
        })
    }

    fn install(&mut self, verified: Verified) -> Result<()> {
        let Verified {
            recipient,
            point,
            delivery,
            tip,
            base,
            sealed,
            proof,
            rebase,
        } = verified;
        if let Some(previous) = &recipient.previous {
            previous.unchanged(self, &recipient)?;
        } else {
            let current = self.new_recipient()?;
            ensure!(
                current.binding == recipient.binding && Arc::ptr_eq(&current.key, &recipient.key)
            );
        }
        let state = self.state.as_mut().context("Locked.")?;
        let tx = self.db.transaction()?;
        let seq = point.seq;
        // Never replay over a local edit, including one persisted by another
        // writer between fetching the first frame and opening this transaction.
        if let Some(previous) = &recipient.previous {
            previous.advance(&tx, &recipient, seq)?;
        } else {
            ensure!(
                tx.execute(
                    "UPDATE identity SET received=?1,applied=?1 WHERE singleton=1 AND binding=?2
             AND counter=0 AND received=0 AND applied=0 AND NOT EXISTS(SELECT 1 FROM journal)
             AND NOT EXISTS(SELECT 1 FROM checkpoint WHERE seq!=0)",
                    params![seq, serde_json::to_vec(&self.binding)?]
                )? == 1,
                "Concurrent local writer."
            );
        }
        tx.execute(
            "INSERT INTO journal(op,seq,envelope) VALUES(?,?,?)",
            params![point.op.to_string(), seq, serde_json::to_vec(&tip)?],
        )?;
        let overlay = if let Some(previous) = &recipient.previous {
            previous.record(
                &tx,
                &recipient,
                seq,
                &proof,
                &base,
                rebase.context("Missing rebase.")?,
            )?
        } else {
            tx.execute_batch(
                "CREATE TABLE join_origin (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                seq INTEGER NOT NULL REFERENCES journal(seq),
                proof TEXT NOT NULL
            ) STRICT;",
            )?;
            tx.execute("INSERT INTO join_origin VALUES(1,?,?)", params![seq, proof])?;
            None
        };
        tx.execute(
            "INSERT OR REPLACE INTO checkpoint VALUES(1,?,?)",
            params![seq, sealed],
        )?;
        if delivery.number > 0 {
            transit::record(&tx, delivery)?;
        }
        tx.commit()?;
        self.applied = seq;
        self.received = seq;
        if recipient.previous.is_none() {
            self.origin = seq;
        }
        state.before_replay = Some(crate::recovery::ReplayView::new(state.view().clone()));
        state.overlay = overlay;
        self.delivery = delivery;
        state.base = base;
        Ok(())
    }
}

impl Shared {
    pub(crate) fn install_join(
        &self,
        point: Point,
        tip: Envelope,
        body: String,
        overlap: Option<Entry>,
        active: impl FnOnce() -> bool,
    ) -> Result<()> {
        let _guard = self
            .snapshot_work
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let account = self.account.get().context("Missing delivery keys.")?;
        let keys = account.history();
        let stream = self.parent.unwrap_or(point.stream);
        let recipient = {
            let db = self
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
            match overlap {
                Some(previous) => db.returning(stream, &keys, previous)?,
                None => db.new_recipient()?,
            }
        };
        let verified = recipient.verify(stream, &keys, point, tip, body)?;
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        // A reconnect that already began replay owns the journal.
        ensure!(active() && account.history().revision() == point.revision);
        db.install(verified)?;
        self.continuity()
            .remember(point.stream, point.seq, point.op);
        self.publish(&db)
    }
}
#[cfg(test)]
mod tests;
