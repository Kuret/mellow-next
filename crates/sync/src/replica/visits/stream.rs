//! One outstanding write per profile. Assign the next counter only at the
//! verified head. An offline clear can discard unsent visits without leaving
//! a hole in the relay's per-author sequence.
use super::{LocalRecords, PROGRESS, Progress, Replica, Revision, SLICE, Seq};
use crate::{
    devices::KeyHistory,
    visits::{BATCH, VisitEdit, VisitRecord},
};
use anyhow::{Context, Result, ensure};
use mellow_wire::{Entry, Envelope, Header, Id, Stop, Stream, VERSION};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SENDING: u32 = 47;

#[derive(Serialize, Deserialize)]
struct Flight {
    inner: Envelope,
    revision: Revision,
    wire: String,
}

impl LocalRecords<'_> {
    fn next_visits(&self, through: i64) -> Result<Option<VisitEdit>> {
        let mut batch = Vec::new();
        let mut size = 0;
        let mut query = self.db.prepare_cached(
            "SELECT id, sealed FROM visits WHERE pending<>0 AND pending=1 ORDER BY rowid LIMIT ?",
        )?;
        let mut rows = query.query([BATCH])?;
        while let Some(row) = rows.next()? {
            let item = self.open_visit(row.get(0)?, row.get(1)?, 0)?;
            ensure!(item.micros > through);
            size += serde_json::to_vec(&item)?.len();
            if !batch.is_empty() && size > 16 * 1024 {
                break;
            }
            batch.push(item);
        }
        drop(rows);
        if batch.is_empty() {
            return Ok(None);
        }
        let mut claim = self
            .db
            .prepare_cached("UPDATE visits SET pending=2 WHERE id=? AND pending=1")?;
        for item in &batch {
            ensure!(claim.execute([item.id.to_string()])? == 1);
        }
        Ok(Some(VisitEdit::Add(batch)))
    }

    fn remove_before(&self, progress: &mut Progress, through: i64) -> Result<()> {
        if through <= progress.cleared {
            return Ok(());
        }
        progress.cleared = through;
        progress.send_clear = false;
        if through >= progress.latest {
            self.db.execute("DELETE FROM visits", [])?;
            progress.sweep = None;
        } else {
            // Search observes the cutoff immediately. When the clear raced
            // with newer visits, recover the encrypted timestamps in slices.
            progress.sweep = Some(0);
        }
        Ok(())
    }

    fn accept_visit(&self, item: &VisitRecord, seq: Seq) -> Result<()> {
        if let Some(old) = self.visit(item.id)? {
            // Only a later title may supersede a visit.
            ensure!(old.micros == item.micros && old.url == item.url);
        }
        self.put_visit(item, false, seq)
    }
}

impl Replica {
    pub(crate) fn visit_position(&self) -> Result<(Stream, Seq)> {
        let db = self.records()?;
        let (stream, _) = db.key.visit_stream(db.binding.stream)?;
        let progress: Progress = db.read(PROGRESS)?;
        ensure!(
            progress.verified <= progress.received
                && (progress.received == 0) == progress.tip.is_none()
        );
        Ok((stream, progress.received))
    }

    pub(crate) fn visit_head(&mut self, head: Seq) -> Result<bool> {
        let mut progress = self.read_local::<Progress>(PROGRESS)?;
        ensure!(progress.received == head);
        if progress.verified == head {
            return Ok(false);
        }
        progress.verified = head;
        self.write_local(PROGRESS, &progress)?;
        Ok(true)
    }

    pub(crate) fn visit_pending(&self) -> Result<bool> {
        let db = self.records()?;
        let progress: Progress = db.read(PROGRESS)?;
        Ok(progress.send_clear || db.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM visits WHERE pending<>0) OR EXISTS(SELECT 1 FROM local_state WHERE slot=?)",
            [SENDING], |row| row.get::<_,bool>(0),
        )?)
    }

    pub(crate) fn visit_upload(&mut self, keys: &KeyHistory) -> Result<Option<Envelope>> {
        if !self.visit_pending()? {
            return Ok(None);
        }
        self.visit_write(|db, progress| {
            ensure!(progress.verified == progress.received && progress.sweep.is_none());
            ensure!(keys.includes(progress.delivery));
            let parent = db.binding.stream;
            let (stream, key) = db.key.visit_stream(parent)?;
            let revision = keys.revision();
            let counter = progress.counter + 1;
            let inner = if let Some(flight) = db.read::<Option<Flight>>(SENDING)? {
                let h = flight.inner.header;
                ensure!(
                    h.stream == stream && h.author == db.binding.device && h.counter == counter
                );
                ensure!(keys.includes(flight.revision));
                if flight.revision == revision {
                    return Ok(Some(Envelope {
                        header: h,
                        sealed: flight.wire,
                    }));
                }
                flight.inner
            } else {
                let edit = if progress.send_clear {
                    progress.send_clear = false;
                    VisitEdit::Clear {
                        through: progress.cleared,
                    }
                } else {
                    let Some(edit) = db.next_visits(progress.cleared)? else {
                        return Ok(None);
                    };
                    edit
                };
                edit.seal(
                    &key,
                    Header {
                        version: VERSION,
                        stream,
                        author: db.binding.device,
                        counter,
                        op: Id::new_v4(),
                    },
                )?
            };
            let header = inner.header;
            let wire = keys.wrap(parent, &inner)?;
            db.write(
                SENDING,
                &Flight {
                    inner,
                    revision,
                    wire: wire.clone(),
                },
            )?;
            Ok(Some(Envelope {
                header,
                sealed: wire,
            }))
        })
    }

    /// The last envelope, not just its ordinal, must overlap on a redial.
    /// The digest covers the exact delivery including its key revision.
    pub(crate) fn receive_visits(
        &mut self,
        items: &mut [Entry],
        keys: &KeyHistory,
        ready: bool,
    ) -> Result<bool, Stop> {
        let mut visible = Vec::new();
        let mut clear = false;
        let mut failure = Stop::Invalid;
        self.visit_write(|db, progress| {
            let parent = db.binding.stream;
            let (stream, key) = db.key.visit_stream(parent)?;
            for entry in items {
                let header = entry.envelope.header;
                ensure!(header.stream == stream && entry.seq != 0);
                let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&entry.envelope)?).into();
                if entry.seq == progress.received {
                    if progress.tip != Some(digest) {
                        failure = Stop::Rollback;
                        anyhow::bail!("The saved position changed.");
                    }
                    continue;
                }
                ensure!(entry.seq == progress.received + 1);
                progress.delivery = keys
                    .unwrap_delivery(parent, &mut entry.envelope, progress.delivery)
                    .map_err(|why| {
                        failure = why;
                        anyhow::anyhow!("Invalid delivery.")
                    })?;
                let edit = VisitEdit::open(&key, &entry.envelope)?;
                if header.author == db.binding.device {
                    ensure!(header.counter == progress.counter + 1);
                    let flight = db
                        .read::<Option<Flight>>(SENDING)?
                        .context("Unexpected receipt.")?;
                    ensure!(flight.inner == entry.envelope);
                    db.db
                        .execute("DELETE FROM local_state WHERE slot=?", [SENDING])?;
                    // A more recent local title is dirty again (1), and a
                    // local clear has already removed the affected rows.
                    db.db.execute(
                        "UPDATE visits SET pending=0 WHERE pending<>0 AND pending=2",
                        [],
                    )?;
                    progress.counter = header.counter;
                } else {
                    match edit {
                        VisitEdit::Clear { through } if through > progress.cleared => {
                            db.remove_before(progress, through)?;
                            clear = true;
                        }
                        VisitEdit::Clear { .. } => {}
                        VisitEdit::Add(batch) => {
                            for item in batch {
                                if item.micros <= progress.cleared {
                                    continue;
                                }
                                db.accept_visit(&item, entry.seq)?;
                                progress.latest = progress.latest.max(item.micros);
                                visible.push((item, entry.seq));
                            }
                        }
                    }
                }
                progress.received = entry.seq;
                progress.tip = Some(digest);
                if ready {
                    progress.verified = entry.seq;
                }
            }
            Ok(())
        })
        .map_err(|_| failure)?;
        let changed = clear || (ready && !visible.is_empty());
        if clear {
            self.state.as_mut().ok_or(Stop::Invalid)?.visits = Default::default();
        } else {
            for (item, seq) in visible {
                self.index_change(item, seq);
            }
        }
        Ok(changed)
    }

    pub(crate) fn sweep_visits(&mut self) -> Result<bool> {
        if self.read_local::<Progress>(PROGRESS)?.sweep.is_none() {
            return Ok(false);
        }
        self.visit_write(|db,progress| {
            let mut query = db.db.prepare_cached(
                "SELECT rowid, id, sealed, received FROM visits WHERE rowid>? ORDER BY rowid LIMIT ?",
            )?;
            let mut rows = query.query(params![progress.sweep,SLICE])?;
            let mut stale = Vec::new();
            let mut count=0;
            while let Some(row)=rows.next()? {
                let rowid:i64=row.get(0)?;
                let item=db.open_visit(row.get(1)?,row.get(2)?,row.get(3)?)?;
                if item.micros<=progress.cleared {stale.push(rowid);}
                progress.sweep=Some(rowid);
                count+=1;
            }
            drop(rows);
            let mut delete=db.db.prepare_cached("DELETE FROM visits WHERE rowid=?")?;
            for rowid in stale { delete.execute([rowid])?; }
            if count<SLICE {progress.sweep=None;}
            Ok(progress.sweep.is_some())
        })
    }
}
