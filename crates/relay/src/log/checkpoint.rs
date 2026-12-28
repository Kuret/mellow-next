//! A cache miss always leaves the ordered log intact. Never skip an edit
//! authored by the recipient, even when the acknowledgement was lost.
use super::{
    Connection, Envelope, Id, Log, OptionalExtension, Result, Revision, Seq, Stream,
    TransactionBehavior, devices, params, setup,
};
use mellow_wire::checkpoint::{INTERVAL, MAX_BYTES, Point, valid_length};

const TOTAL: usize = 32 * 1024 * 1024;

pub(crate) struct Saved {
    pub point: Point,
    pub tip: Envelope,
    pub overlap: Option<super::Entry>,
    pub sealed: Vec<u8>,
}

fn eligible(
    db: &Connection,
    server: Id,
    device: Id,
    stream: Stream,
    revision: Revision,
) -> Result<bool> {
    if server != stream.server || !revision.valid() || devices::latest(db)? != revision {
        return Ok(false);
    }
    let Some(owner) = setup::personal(db, server)? else {
        return Ok(false);
    };
    if !Log::member(db, device, owner.scope)? {
        return Ok(false);
    }
    // A personal relay may also contain a synthetic stream. Never infer
    // membership from an unrelated enrollment or from a supplied parent.
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM admissions a JOIN streams s ON s.scope=?1 AND s.epoch=?2
        LEFT JOIN scopes child ON child.child=s.scope
        WHERE a.device=?3 AND a.scope=?4 AND a.epoch=?5 AND a.retired=0 AND
        (s.scope=a.scope OR (child.parent=a.scope AND child.parent_epoch=a.epoch)))",
        params![
            stream.scope.to_string(),
            stream.epoch.to_string(),
            device.to_string(),
            owner.scope.to_string(),
            owner.epoch.to_string()
        ],
        |r| r.get(0),
    )?)
}

fn tip(db: &Connection, point: Point) -> Result<Option<Envelope>> {
    let raw: Option<Vec<u8>> = db
        .query_row(
            "SELECT l.envelope FROM log l JOIN streams s USING(scope)
        WHERE l.scope=?1 AND l.seq=?2 AND l.op=?3 AND s.head>=?2 AND length(l.envelope)<=?4",
            params![
                point.stream.scope.to_string(),
                point.seq,
                point.op.to_string(),
                mellow_wire::MAX_FRAME
            ],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else { return Ok(None) };
    let envelope: Envelope = serde_json::from_slice(&raw)?;
    Ok(point.matches(&envelope).then_some(envelope))
}

fn accepts(db: &Connection, server: Id, device: Id, point: Point, bytes: u32) -> Result<bool> {
    if !point.valid()
        || point.author != device
        || !valid_length(bytes)
        || !eligible(db, server, device, point.stream, point.revision)?
        || tip(db, point)?.is_none()
    {
        return Ok(false);
    }
    let scope = point.stream.scope.to_string();
    let previous: Option<Seq> = db
        .query_row(
            "SELECT seq FROM join_checkpoint WHERE scope=?",
            [&scope],
            |r| r.get(0),
        )
        .optional()?;
    if previous.is_some_and(|seq| point.seq < seq.saturating_add(INTERVAL)) {
        return Ok(false);
    }
    let used: usize = db.query_row(
        "SELECT COALESCE(SUM(length(sealed)),0) FROM join_checkpoint WHERE scope!=?",
        [&scope],
        |r| r.get(0),
    )?;
    Ok(used.saturating_add(bytes as usize) <= TOTAL)
}

// A large standing tab library can dwarf a few hundred small edits.
// The overlap and the tip travel on both paths. Compare the encrypted
// snapshot against the actual edits strictly between them. The 256-byte
// lower bound avoids scanning long gaps and bounds the scan to 32K rows
// even for the largest allowable snapshot.
fn worthwhile(db: &Connection, scope: &str, after: Seq, seq: Seq, bytes: u64) -> Result<bool> {
    if after == 0 || bytes <= (seq - after - 1).saturating_mul(256) {
        return Ok(true);
    }
    let range: u64 = db.query_row(
        "SELECT COALESCE(SUM(length(envelope)),0) FROM log WHERE scope=? AND seq>? AND seq<?",
        params![scope, after, seq],
        |r| r.get(0),
    )?;
    Ok(bytes < range)
}

impl Log {
    pub(crate) fn checkpoint_access(
        &self,
        device: Id,
        stream: Stream,
        revision: Revision,
    ) -> Result<bool> {
        eligible(&self.db, self.server, device, stream, revision)
    }

    pub(crate) fn offers_checkpoint(&self, device: Id, point: Point, bytes: u32) -> Result<bool> {
        accepts(&self.db, self.server, device, point, bytes)
    }

    pub(crate) fn save_checkpoint(
        &mut self,
        device: Id,
        point: Point,
        sealed: Vec<u8>,
    ) -> Result<bool> {
        if sealed.len() > MAX_BYTES {
            return Ok(false);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // The socket never holds the database lock. Membership, delivery
        // revision, quota and a racing newer publisher must all be rechecked.
        if !accepts(&tx, self.server, device, point, sealed.len() as u32)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO join_checkpoint(scope,seq,point,sealed) VALUES(?,?,?,?)
             ON CONFLICT(scope) DO UPDATE SET seq=excluded.seq,point=excluded.point,sealed=excluded.sealed",
            params![point.stream.scope.to_string(),point.seq,serde_json::to_vec(&point)?,sealed])?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn cached_position(&self, stream: Stream) -> Result<Seq> {
        Ok(self.db.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM join_checkpoint WHERE scope=?",
            [stream.scope.to_string()],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn has_checkpoint(
        &self,
        device: Id,
        stream: Stream,
        revision: Revision,
        after: Seq,
    ) -> Result<bool> {
        // The transfer rechecks the anchor, prefix, sender, recipient and
        // key revision in one SQLite snapshot.
        let scope = stream.scope.to_string();
        let found: Option<(Seq, u64)> = self
            .db
            .query_row(
                "SELECT seq,length(sealed) FROM join_checkpoint WHERE scope=?1 AND seq>=?3
             AND NOT EXISTS(SELECT 1 FROM log WHERE scope=?1 AND author=?2 AND seq>?4)",
                params![
                    scope,
                    device.to_string(),
                    after.saturating_add(INTERVAL),
                    after
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((seq, bytes)) = found else {
            return Ok(false);
        };
        Ok(self.checkpoint_access(device, stream, revision)?
            && worthwhile(&self.db, &scope, after, seq, bytes)?)
    }

    pub(crate) fn load_checkpoint(
        &self,
        device: Id,
        stream: Stream,
        revision: Revision,
        after: Seq,
    ) -> Result<Option<Saved>> {
        let tx = self.db.unchecked_transaction()?;
        if !eligible(&tx, self.server, device, stream, revision)? {
            return Ok(None);
        }
        let scope = stream.scope.to_string();
        let data:Option<(Seq,Vec<u8>,u32)>=tx.query_row(
            "SELECT seq,point,length(sealed) FROM join_checkpoint WHERE scope=? AND length(point)<=1024",
            [&scope], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((seq, raw, bytes)) = data else {
            return Ok(None);
        };
        let point: Point = serde_json::from_slice(&raw)?;
        if !point.valid()
            || point.stream != stream
            || point.seq != seq
            || seq < after.saturating_add(INTERVAL)
            || !worthwhile(&tx, &scope, after, seq, bytes.into())?
            || point.author == device
            || point.revision != revision
            || !valid_length(bytes)
            || !eligible(&tx, self.server, point.author, stream, revision)?
        {
            return Ok(None);
        }
        // Never skip an unknown earlier edit made with this device identity,
        // or use a cached point to conceal a missing prefix.
        let complete: bool = tx.query_row(
            "SELECT (SELECT count(*) FROM log WHERE scope=?1 AND seq BETWEEN 1 AND ?2)=?2
            AND NOT EXISTS(SELECT 1 FROM log WHERE scope=?1 AND author=?3 AND seq>?4)",
            params![scope, seq, device.to_string(), after],
            |r| r.get(0),
        )?;
        if !complete {
            return Ok(None);
        }
        let Some(tip) = tip(&tx, point)? else {
            return Ok(None);
        };
        let overlap = if after == 0 {
            None
        } else {
            // The overlap and the snapshot must come from the same
            // transaction, even if a replacement is published concurrently.
            let (op, bytes): (String, Vec<u8>) = tx.query_row(
                "SELECT op,envelope FROM log WHERE scope=? AND seq=? AND length(envelope)<=?",
                params![scope, after, mellow_wire::MAX_FRAME],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let envelope: Envelope = serde_json::from_slice(&bytes)?;
            if envelope.header.stream != stream || envelope.header.op.to_string() != op {
                return Ok(None);
            }
            Some(super::Entry {
                seq: after,
                envelope,
            })
        };
        let sealed = tx.query_row(
            "SELECT sealed FROM join_checkpoint WHERE scope=?",
            [&scope],
            |r| r.get(0),
        )?;
        Ok(Some(Saved {
            point,
            tip,
            sealed,
            overlap,
        }))
    }
}
#[cfg(test)]
mod tests;
