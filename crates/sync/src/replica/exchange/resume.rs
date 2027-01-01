//! A returning client accepts only a gap of other devices' edits.
//! The exact old tip, all local counters and receipts stay in the
//! journal. Rebase against a verified model outside the writer lock.
use super::{Base, KeyHistory, Model, Point, Recipient, Replica, Revision, Stream, check_header};
use crate::{needs, records::LocalRecords, recovery::PeerChanges, replica::spans};
use anyhow::{Context, Result, ensure};
use mellow_model::{Command, Id};
use mellow_wire::{Entry, Seq, checkpoint::INTERVAL};
use rusqlite::{Transaction, params};
use std::collections::VecDeque;
use std::sync::Arc;

pub(super) struct Previous {
    start: Entry,
    delivery: Revision,
    counter: u64,
    confirmed: Option<(u64, Id)>,
    base: Base,
    visible: Arc<Model>,
    pending: VecDeque<(Id, Command)>,
}

pub(super) struct Rebase {
    changes: PeerChanges,
    pub(super) overlay: Option<Arc<Model>>,
}

impl Replica {
    pub(super) fn returning(
        &self,
        account: Stream,
        keys: &KeyHistory,
        mut start: Entry,
    ) -> Result<Recipient> {
        let state = self.state.as_ref().context("Locked.")?;
        ensure!(
            start.seq != 0
                && start.seq == self.received
                && self.applied == start.seq
                && self.held.is_none()
                && state.pending.len() <= INTERVAL as usize
        );
        let delivery = keys
            .unwrap_delivery(account, &mut start.envelope, self.delivery)
            .map_err(|_| anyhow::anyhow!("Invalid delivery record."))?;
        let header = start.envelope.header;
        check_header(&header, self.binding)?;
        ensure!(delivery == self.delivery && state.base.last_edit == Some(header.op));
        let raw: Vec<u8> = self.db.query_row(
            "SELECT envelope FROM journal WHERE seq=? AND op=?",
            params![start.seq, header.op.to_string()],
            |r| r.get(0),
        )?;
        ensure!(raw == serde_json::to_vec(&start.envelope)?);
        let count = self
            .counter
            .checked_sub(state.pending.len() as u64)
            .context("Invalid local counter.")?;
        let confirmed = if count == 0 {
            None
        } else {
            let op: String = self.db.query_row(
                "SELECT op FROM journal WHERE local_counter=? AND seq IS NOT NULL AND seq<=?",
                params![count, start.seq],
                |r| r.get(0),
            )?;
            Some((count, op.parse()?))
        };
        Ok(Recipient {
            binding: self.binding,
            key: state.key.clone(),
            previous: Some(Box::new(Previous {
                start,
                delivery,
                counter: self.counter,
                confirmed,
                base: state.base.clone(),
                visible: state.view().clone(),
                pending: state.pending.clone(),
            })),
        })
    }
}

impl Previous {
    pub(super) fn prepare(
        &self,
        recipient: &Recipient,
        point: Point,
        finish: &Entry,
        delivery: Revision,
        base: &mut Base,
    ) -> Result<(Rebase, String)> {
        let old = &self.base.model;
        let new = &base.model;
        // A missing author summary, a lost acknowledgement or an unknown
        // close order falls back to regular replay. Never infer a receipt
        // from the visible effect of an edit.
        ensure!(
            point.seq >= self.start.seq.saturating_add(INTERVAL)
                && (self.delivery == delivery || self.delivery.number < delivery.number)
                && base.trail.covers(point.seq, finish.envelope.header, new)
                && base.trail.last_for(recipient.binding.device) == self.confirmed
                && base.trail.follows(&self.base.trail)
                && old.closed.is_subset(&new.closed)
                && needs::kept(old, new)
                && new.protected.starts_with(&old.protected)
                && old
                    .spaces
                    .keys()
                    .all(|id| new.spaces.contains_key(id) || new.closed.contains(id))
                && old
                    .grids
                    .keys()
                    .all(|id| new.grids.contains_key(id) || new.closed.contains(id))
                && old.nodes.keys().all(|id| new.closed.contains(id)
                    || (new.nodes.contains_key(id)
                        && new.tab(*id).is_some() == old.tab(*id).is_some()))
        );
        let changes = PeerChanges::between(
            &self.visible,
            new,
            base.trail.closes(),
            base.trail.members(),
            &self.pending,
        )?;
        let overlay = (!self.pending.is_empty()).then(|| {
            let mut view = new.as_ref().clone();
            for (op, command) in &self.pending {
                // Incompatible edits remain in the outbox until the relay
                // orders them, just as on ordinary contiguous delivery.
                let _ = view.apply(*op, command);
            }
            Arc::new(view)
        });
        base.lost = self.base.lost.clone();
        let proof = recipient.key.seal(
            spans::context(recipient.binding, &self.start, finish),
            &delivery,
        )?;
        Ok((Rebase { changes, overlay }, proof))
    }

    pub(super) fn unchanged(&self, db: &Replica, recipient: &Recipient) -> Result<()> {
        let state = db.state.as_ref().context("Locked.")?;
        ensure!(
            db.binding == recipient.binding
                && Arc::ptr_eq(&state.key, &recipient.key)
                && db.applied == self.start.seq
                && db.received == self.start.seq
                && db.counter == self.counter
                && db.delivery == self.delivery
                && db.held.is_none()
                && state.pending.len() == self.pending.len()
                && Arc::ptr_eq(state.view(), &self.visible)
        );
        Ok(())
    }

    pub(super) fn advance(
        &self,
        tx: &Transaction<'_>,
        recipient: &Recipient,
        seq: Seq,
    ) -> Result<()> {
        ensure!(
            tx.execute(
                "UPDATE identity SET received=?1,applied=?1 WHERE singleton=1 AND binding=?2
             AND counter=?3 AND received=?4 AND applied=?4
             AND EXISTS(SELECT 1 FROM journal WHERE seq=?4 AND envelope=?5)
             AND NOT EXISTS(SELECT 1 FROM journal WHERE seq IS NULL AND receipt IS NOT NULL)
             AND (SELECT count(*) FROM journal WHERE seq IS NULL)=?6",
                params![
                    seq,
                    serde_json::to_vec(&recipient.binding)?,
                    self.counter,
                    self.start.seq,
                    serde_json::to_vec(&self.start.envelope)?,
                    self.pending.len()
                ]
            )? == 1,
            "Concurrent local writer."
        );
        Ok(())
    }

    pub(super) fn record(
        &self,
        tx: &Transaction<'_>,
        recipient: &Recipient,
        seq: Seq,
        proof: &str,
        base: &Base,
        rebase: Rebase,
    ) -> Result<Option<Arc<Model>>> {
        tx.execute_batch(include_str!("../span.sql"))?;
        tx.execute(
            "INSERT INTO resume_span VALUES(?,?,?)",
            params![self.start.seq, seq, proof],
        )?;
        rebase.changes.save(
            &LocalRecords {
                db: tx,
                binding: recipient.binding,
                key: &recipient.key,
            },
            &self.visible,
            None,
            self.pending.iter(),
            || rebase.overlay.as_ref().unwrap_or(&base.model).clone(),
        )?;
        Ok(rebase.overlay)
    }
}
