//! Client-authored snapshots only contain committed browser structure.
//! The journal retains the real edit at the anchor so regular reconnections
//! can check the overlapping edit, including a cold start while locked.
use super::{Command, Envelope, Key, Model, Replica, Revision, Stream, check_header};
use crate::{client::Shared, devices::KeyHistory};
use anyhow::{Context, Result, ensure};
use mellow_wire::checkpoint::{INTERVAL, MAX_BYTES, Point, VERSION, valid_length};
use std::io::{self, Write};
use std::sync::Arc;

// Count the serialized bytes before allocating the plaintext. Allow for
// the nonce, tag, base64url and a second sealed string after key rotation.
struct Budget(usize);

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

struct Source {
    point: Point,
    delivery: Revision,
    tip: Envelope,
    model: Arc<Model>,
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
            key,
        } = self;
        let _ = key.open::<Command>(("command", tip.header), &tip.sealed)?;
        let allowance = MAX_BYTES * 3 / 4 - 40;
        let max = if point.revision.number == 0 {
            allowance
        } else {
            (allowance - 2) * 3 / 4 - 40
        };
        serde_json::to_writer(Budget(max), &model)?;
        let context = context(account, point, delivery, &tip);
        let sealed = key.seal(&context, &model)?;
        let verified = key.open::<Model>(&context, &sealed)?;
        verified.validate()?;
        ensure!(verified == *model, "Checkpoint verification failed.");
        let body = keys.wrap_checkpoint(account, point, sealed)?;
        ensure!(valid_length(u32::try_from(body.len())?));
        Ok((point, body))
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
