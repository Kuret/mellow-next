mod bootstrap;
mod exchange;
mod progress;
mod resize;
mod spans;
mod trail;
mod transit;
mod visits;
use crate::{Key, needs, records::LocalRecords, recovery};
use anyhow::{Context, Result, ensure};
use mellow_model::{Command, Conflict, Model, ProtectedSpace};
use mellow_wire::devices::Revision;
use mellow_wire::{Entry, Envelope, Header, Id, MAX_PAYLOAD, Seq, Stop, Stream, VERSION};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub device: Id,
    pub stream: Stream,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LostEdit {
    pub op: Id,
    pub command: Command,
    pub reason: Conflict,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Base {
    model: Arc<Model>,
    lost: Arc<Vec<LostEdit>>,
    #[serde(default)]
    last_edit: Option<Id>,
    #[serde(default)]
    trail: Arc<trail::Trail>,
}

struct Unlocked {
    key: Arc<Key>,
    base: Base,
    pending: VecDeque<(Id, Command)>,
    overlay: Option<Arc<Model>>,
    before_replay: Option<recovery::ReplayView>,
    visits: visits::Index,
}

impl crate::Client {
    pub fn password_hint_keys(
        &self,
        device: &Key,
        space: Id,
        account: Id,
        selector: Id,
        access: Id,
    ) -> Result<crate::PasswordHintKeys> {
        let db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let records = db.records()?;
        records
            .key
            .password_hint_keys(device, records.binding, space, account, selector, access)
    }
}

impl Base {
    fn seal(&self, key: &Key, binding: Binding, seq: Seq) -> Result<String> {
        let context = ("base", VERSION, binding, seq);
        let sealed = key.seal(context, &needs::Form::new(&self.model, self))?;
        let verified: Base = needs::open(key, context, &sealed)?;
        verified.model.validate()?;
        ensure!(
            verified.model == self.model
                && verified.lost == self.lost
                && verified.last_edit == self.last_edit
                && verified.trail == self.trail,
            "Checkpoint verification failed."
        );
        Ok(sealed)
    }

    fn apply(&mut self, h: Header, command: Command, me: Id) {
        self.last_edit = Some(h.op);
        let closed = match &command {
            Command::Close { id, group } if self.model.tab(*id).is_some() => {
                Some((*id, recovery::Member::from_close(&h, *group)))
            }
            _ => None,
        };
        let result = Arc::make_mut(&mut self.model).apply(h.op, &command);
        Arc::make_mut(&mut self.trail).observe(h, closed.filter(|_| result.is_ok()));
        if let Err(reason) = result
            && h.author == me
            && !recovery::already_restored(&self.model, &command)
        {
            Arc::make_mut(&mut self.lost).push(LostEdit {
                op: h.op,
                command,
                reason,
            });
        }
    }
}

impl Unlocked {
    fn rebuild(&mut self) {
        self.overlay = (!self.pending.is_empty()).then(|| {
            let mut view = self.base.model.as_ref().clone();
            for (op, command) in &self.pending {
                // A rebase conflict stays in the outbox until its position in the log is known.
                let _ = view.apply(*op, command);
            }
            Arc::new(view)
        });
    }

    fn view(&self) -> &Arc<Model> {
        self.overlay.as_ref().unwrap_or(&self.base.model)
    }
}

/// One encrypted stream, with one writer per client database. The committed journal
/// is authoritative. Checkpoints accelerate replay without truncating recovery data.
pub struct Replica {
    db: Connection,
    binding: Binding,
    origin: Seq,
    received: Seq,
    pub(crate) delivery: Revision,
    applied: Seq,
    counter: u64,
    state: Option<Unlocked>,
    outbox_verified: bool,
    pub(crate) held: Option<Stop>,
}

pub(crate) fn decode_failure(error: &anyhow::Error) -> Stop {
    if error.is::<serde_json::Error>() {
        Stop::Unsupported
    } else {
        Stop::Invalid
    }
}

fn check_header(header: &Header, binding: Binding) -> Result<()> {
    ensure!(header.version == VERSION, "Unsupported operation version.");
    ensure!(
        header.stream == binding.stream
            && !header.author.is_nil()
            && !header.op.is_nil()
            && header.counter > 0,
        "Invalid operation header."
    );
    Ok(())
}

impl Replica {
    pub fn open(path: &Path, binding: Binding, key: Key) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        db.execute_batch(include_str!("schema.sql"))?;
        let identity = serde_json::to_vec(&binding)?;
        let proof = key.seal(("binding", VERSION, binding), &true)?;
        db.execute(
            "INSERT OR IGNORE INTO identity VALUES(1,?,?,0,0,0)",
            params![identity, proof],
        )?;
        let mut replica = Self::load(db, binding, &identity)?;
        replica.unlock(key)?;
        Ok(replica)
    }

    /// Read one consistent snapshot of a device's offline-only profile.
    /// No schema creation, migration, network, checkpoint or pending write.
    pub fn read_offline_model(path: &Path, binding: Binding, key: Key) -> Result<Arc<Model>> {
        use rusqlite::OpenFlags;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("BEGIN DEFERRED")?;
        let mut replica = Self::load(db, binding, &serde_json::to_vec(&binding)?)?;
        ensure!(replica.received == 0, "Expected an offline-only profile.");
        replica.unlock(key)?;
        let state = replica.state.as_ref().context("Locked.")?;
        ensure!(
            state.pending.len() as u64 == replica.counter,
            "Incomplete local profile."
        );
        let view = Arc::clone(state.view());
        view.validate()?;
        Ok(view)
    }

    /// Resume receipt into a previously initialized journal. No new identity,
    /// schema or password proof is ever written from a locked device.
    pub fn open_locked(path: &Path, binding: Binding) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch("PRAGMA synchronous=FULL;")?;
        Self::load(db, binding, &serde_json::to_vec(&binding)?)
    }

    fn load(db: Connection, binding: Binding, identity: &[u8]) -> Result<Self> {
        let (stored, counter, received, applied): (Vec<u8>, u64, Seq, Seq) = db.query_row(
            "SELECT binding,counter,received,applied FROM identity",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        ensure!(
            identity == stored,
            "The local data belongs to another device or stream."
        );
        // A missing unconfirmed operation may leave MAX(local_counter)
        // unchanged. Both unique sequences must be complete, including the
        // part covered by a checkpoint. Only a sealed first sync or a
        // verified interval of peer edits may omit committed entries.
        let origin = bootstrap::origin(&db)?;
        let skipped = spans::skipped(&db, origin, applied)?;
        let (entries, last, locals, counter_end, invalid): (Seq, Seq, u64, u64, u64) = db
            .query_row(
                "SELECT count(seq),COALESCE(MAX(seq),0),count(local_counter),
                    COALESCE(MAX(local_counter),0),count(*) FILTER(
                        WHERE seq<? OR local_counter<=0 OR receipt<=0 OR receipt!=seq
                        OR (receipt IS NOT NULL AND local_counter IS NULL))
               FROM journal",
                [origin.max(1)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        ensure!(
            invalid == 0
                && origin <= applied
                && received == entries + origin.saturating_sub(1) + skipped
                && last == received
                && locals == counter
                && counter_end == counter
                && applied <= received,
            "The local journal is incomplete."
        );
        Ok(Self {
            delivery: transit::latest(&db)?,
            db,
            binding,
            origin,
            received,
            applied,
            counter,
            state: None,
            outbox_verified: false,
            held: None,
        })
    }

    pub(crate) fn replay_view(&mut self, replaying: bool) {
        if let Some(state) = self.state.as_mut() {
            if !replaying {
                state.before_replay = None;
            } else if state.before_replay.is_none() {
                state.before_replay = Some(recovery::ReplayView::new(state.view().clone()));
            }
        }
    }

    pub fn lock(&mut self) {
        self.state = None;
    }
    pub fn unlock(&mut self, key: Key) -> Result<()> {
        ensure!(self.state.is_none(), "Already unlocked.");
        let proof: String = self
            .db
            .query_row("SELECT proof FROM identity", [], |r| r.get(0))?;
        ensure!(
            key.open::<bool>(("binding", VERSION, self.binding), &proof)?,
            "Wrong key."
        );
        let checkpoint: Option<(Seq, String)> = self
            .db
            .query_row("SELECT seq,sealed FROM checkpoint", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let (mut cursor, mut base) = match checkpoint {
            Some((seq, sealed)) => {
                ensure!(
                    seq <= self.applied,
                    "The checkpoint is ahead of the journal."
                );
                let context = ("base", VERSION, self.binding, seq);
                let base: Base = needs::open(&key, context, &sealed)?;
                if base.model.spaces.len() > 1 && base.model.space_order.is_empty() {
                    // Older checkpoints didn't retain Space order. This store
                    // keeps the complete authenticated journal, checked on open.
                    (0, Base::default())
                } else {
                    base.model.validate()?;
                    (seq, base)
                }
            }
            None => (0, Base::default()),
        };
        self.verify_origin(&key, cursor, base.last_edit)?;
        self.verify_spans(&key, cursor, base.last_edit)?;
        let mut pending = VecDeque::new();
        let mut catch_up = recovery::CatchUp::default();
        let mut read_through = cursor;
        let mut held = None;
        {
            let mut query = self.db.prepare(
                "SELECT seq,envelope,op,local_counter FROM journal WHERE seq>? OR seq IS NULL
                ORDER BY seq IS NULL,seq,local_counter",
            )?;
            let mut rows = query.query([cursor])?;
            while let Some(row) = rows.next()? {
                let seq: Option<Seq> = row.get(0)?;
                let envelope: Envelope = serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)?;
                let h = envelope.header;
                check_header(&h, self.binding)?;
                let local: Option<u64> = row.get(3)?;
                ensure!(
                    row.get::<_, String>(2)? == h.op.to_string()
                        && local == (self.binding.device == h.author).then_some(h.counter),
                    "Mismatched journal entry."
                );
                if let Some(seq) = seq {
                    ensure!(seq == read_through + 1, "Gap in the local journal.");
                    read_through = seq;
                }
                // A locked receiver checks headers and stores ciphertext before
                // it can authenticate an edit. Keep the valid prefix usable if
                // a peer sent something this version cannot apply. A wrong
                // password, a broken applied prefix or a bad local edit is
                // never recoverable this way.
                if held.is_some() && local.is_none() {
                    continue;
                }
                let command = match key.open::<Command>(("command", h), &envelope.sealed) {
                    Ok(value) => value,
                    Err(error) if local.is_none() && seq.is_some_and(|s| s > self.applied) => {
                        held = Some(decode_failure(&error));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if let Some(seq) = seq.filter(|_| held.is_none()) {
                    if seq > self.applied {
                        catch_up.observe(&base.model, self.binding.device, &h, &command);
                    }
                    base.apply(h, command, self.binding.device);
                    cursor = seq;
                } else {
                    // An acknowledged local edit beyond the first unverified
                    // entry stays in the overlay. It must not be sent twice.
                    pending.push_back((h.op, command));
                }
            }
        }
        ensure!(
            read_through == self.received && cursor >= self.applied,
            "Replay did not reach the saved cursor."
        );
        base.model.validate()?;
        let mut state = Unlocked {
            key: Arc::new(key),
            base,
            pending,
            overlay: None,
            before_replay: None,
            visits: visits::Index::default(),
        };
        state.rebuild();
        if self.applied != cursor {
            let tx = self.db.transaction()?;
            catch_up.save(
                &LocalRecords {
                    db: &tx,
                    binding: self.binding,
                    key: &state.key,
                },
                &state.pending,
                state.view(),
            )?;
            ensure!(
                tx.execute(
                    "UPDATE identity SET applied=? WHERE applied=? AND received=?",
                    params![cursor, self.applied, self.received]
                )? == 1,
                "Concurrent receiver."
            );
            tx.commit()?;
            self.applied = cursor;
        }
        self.state = Some(state);
        self.held = held;
        self.outbox_verified = held.is_none();
        Ok(())
    }

    pub(crate) fn isolated_space_key(&self, id: Option<Id>) -> Result<(ProtectedSpace, Key)> {
        let state = self.state.as_ref().context("Locked.")?;
        let Some(id) = id else {
            return state.key.isolate_space(self.binding.stream);
        };
        let model = self.snapshot().context("Locked.")?;
        let entry = model
            .protected
            .iter()
            .find(|e| e.id == id)
            .context("Unknown Space.")?;
        let key = state.key.open_isolated(self.binding.stream, entry)?;
        Ok((entry.clone(), key))
    }

    // The delivery record is intentionally available for receipt while the
    // browser is locked. Its key cannot open the model, outbox or vault.
    pub(crate) fn delivery_records<'a>(&'a self, key: &'a Key) -> LocalRecords<'a> {
        LocalRecords {
            db: &self.db,
            binding: self.binding,
            key,
        }
    }

    fn records(&self) -> Result<LocalRecords<'_>> {
        Ok(LocalRecords {
            db: &self.db,
            binding: self.binding,
            key: &self.state.as_ref().context("Locked.")?.key,
        })
    }

    pub fn read_local<T: serde::de::DeserializeOwned + Default>(&self, slot: u32) -> Result<T> {
        self.records()?.read(slot)
    }

    pub fn write_local(&self, slot: u32, value: &impl Serialize) -> Result<()> {
        self.records()?.write(slot, value)
    }

    /// Remove related device-only records together. No shared command or
    /// checkpoint is affected, even if an old local value no longer decodes.
    pub fn forget_local(&self, slots: std::ops::RangeInclusive<u32>) -> Result<()> {
        self.state.as_ref().context("Locked.")?;
        self.db.execute(
            "DELETE FROM local_state WHERE slot BETWEEN ? AND ?",
            params![slots.start(), slots.end()],
        )?;
        Ok(())
    }

    pub fn checkpoint(&self) -> Result<()> {
        let state = self.state.as_ref().context("Locked.")?;
        let sealed = state.base.seal(&state.key, self.binding, self.applied)?;
        self.db.execute(
            "INSERT OR REPLACE INTO checkpoint VALUES(1,?,?)",
            params![self.applied, sealed],
        )?;
        Ok(())
    }

    pub fn binding(&self) -> Binding {
        self.binding
    }
    pub fn received(&self) -> Seq {
        self.received
    }
    /// One indexed lookup on startup. A cold locked journal can make the
    /// same continuity claim without access to decrypted commands.
    pub(crate) fn received_op(&self) -> Result<Option<Id>> {
        if self.received == 0 {
            return Ok(None);
        }
        let op: String =
            self.db
                .query_row("SELECT op FROM journal WHERE seq=?", [self.received], |r| {
                    r.get(0)
                })?;
        Ok(Some(op.parse()?))
    }

    pub fn applied(&self) -> Seq {
        self.applied
    }
    pub fn view(&self) -> Option<&Model> {
        self.state.as_ref().map(|state| state.view().as_ref())
    }

    /// Share the immutable projection with observers. The next edit copies only
    /// if a snapshot still holds the model being modified.
    pub(crate) fn snapshot(&self) -> Option<Arc<Model>> {
        self.state.as_ref().map(|state| state.view().clone())
    }
    /// The last edit in the projected order, including offline work. A locked
    /// replica may receive envelopes without revealing their edit IDs in the UI.
    pub fn last_edit(&self) -> Option<Id> {
        let state = self.state.as_ref()?;
        state
            .pending
            .back()
            .map(|(op, _)| *op)
            .or(state.base.last_edit)
    }

    /// An offline edit can leave the projected tree before its conflicting
    /// receipt arrives. Protect it both while pending and once rejected.
    pub(crate) fn settled(&self, revision: Id) -> bool {
        self.state.as_ref().is_some_and(|s| {
            !s.pending.iter().any(|(op, _)| *op == revision)
                && !s.base.lost.iter().any(|edit| edit.op == revision)
        })
    }

    pub fn lost(&self) -> Option<&[LostEdit]> {
        self.state.as_ref().map(|s| s.base.lost.as_slice())
    }

    pub fn local(&mut self, command: Command) -> Result<Envelope> {
        self.local_transaction([(Id::new_v4(), command)], None)
    }

    pub fn local_with<T: Serialize + serde::de::DeserializeOwned + Default>(
        &mut self,
        slot: u32,
        prepare: impl FnOnce(&Model, &mut T) -> Result<Command>,
    ) -> Result<Envelope> {
        let mut record: T = self.read_local(slot)?;
        let command = prepare(self.view().context("Locked.")?, &mut record)?;
        self.local_transaction(
            [(Id::new_v4(), command)],
            Some((slot, self.records()?.seal(slot, &record)?)),
        )
    }

    /// Save a set of ordinary operations with one device-only record. A
    /// failure anywhere rolls back the full group, including its counters.
    /// Each operation still receives its own place in the shared stream.
    pub fn local_group_with<T: Serialize>(
        &mut self,
        slot: u32,
        prepare: impl FnOnce(&Model) -> Result<(Vec<Command>, T)>,
    ) -> Result<Envelope> {
        let (commands, record) = prepare(self.view().context("Locked.")?)?;
        self.local_transaction(
            commands.into_iter().map(|command| (Id::new_v4(), command)),
            Some((slot, self.records()?.seal(slot, &record)?)),
        )
    }

    pub(crate) fn local_batch(
        &mut self,
        prepare: impl FnOnce(&Model, &mut dyn FnMut(Command) -> Id) -> Result<()>,
    ) -> Result<Envelope> {
        let mut edits = Vec::new();
        prepare(self.view().context("Locked.")?, &mut |command| {
            let op = Id::new_v4();
            edits.push((op, command));
            op
        })?;
        self.local_transaction(edits, None)
    }

    pub(crate) fn close_reviewed(
        &mut self,
        tabs: &[Id],
        review: impl FnOnce(&Model) -> Result<()>,
    ) -> Result<Envelope> {
        use recovery::{CLOSED, ClosedTab};
        let model = self.view().context("Locked.")?;
        review(model)?;
        let mut list = self.read_local::<Vec<ClosedTab>>(CLOSED)?;
        ClosedTab::push_selection(model, tabs, &mut list)?;
        let sealed = self.records()?.seal(CLOSED, &list)?;
        let first = Id::new_v4();
        let count = u32::try_from(tabs.len())?;
        let commands = tabs.iter().enumerate().map(|(index, &id)| {
            let op = if index == 0 { first } else { Id::new_v4() };
            let group = mellow_model::CloseGroup {
                first,
                index: index as u32,
                count,
            };
            (
                op,
                Command::Close {
                    id,
                    group: Some(group),
                },
            )
        });
        self.write_commands(commands, Some((CLOSED, sealed)), Some(tabs))
    }

    fn local_transaction(
        &mut self,
        commands: impl IntoIterator<Item = (Id, Command)>,
        record: Option<(u32, String)>,
    ) -> Result<Envelope> {
        self.write_commands(commands, record, None)
    }

    fn write_commands(
        &mut self,
        commands: impl IntoIterator<Item = (Id, Command)>,
        record: Option<(u32, String)>,
        reviewed: Option<&[Id]>,
    ) -> Result<Envelope> {
        let state = self.state.as_mut().context("Locked.")?;
        let mut view = state.view().as_ref().clone();
        let mut counter = self.counter;
        let mut pending = Vec::new();
        let mut last = None;
        let tx = self.db.transaction()?;
        if let Some((slot, sealed)) = record {
            LocalRecords::write_sealed(&tx, slot, &sealed)?;
        }
        {
            let mut insert =
                tx.prepare_cached("INSERT INTO journal(op,local_counter,envelope) VALUES(?,?,?)")?;
            let mut removal = false;
            for (op, command) in commands {
                // An importer or a layout action must never turn a stale
                // list into a batch of deletes. Only pre-existing items count.
                let removes = match command {
                    Command::Close { id, .. } => state.view().nodes.contains_key(&id),
                    Command::RemoveEmptySpace { id, .. } => state.view().spaces.contains_key(&id),
                    _ => false,
                };
                if let Some(approved) = reviewed {
                    ensure!(
                        matches!(command, Command::Close { id, .. } if approved.get(pending.len()) == Some(&id))
                    );
                } else {
                    ensure!(!matches!(command, Command::Close { group: Some(_), .. }));
                    ensure!(
                        !(removal && removes),
                        "Review the selected tabs before closing them."
                    );
                }
                removal |= removes;
                view.apply(op, &command)?;
                counter = counter
                    .checked_add(1)
                    .context("Device counter exhausted.")?;
                let header = Header {
                    version: VERSION,
                    stream: self.binding.stream,
                    author: self.binding.device,
                    counter,
                    op,
                };
                let sealed = state.key.seal(("command", header), &command)?;
                ensure!(sealed.len() <= MAX_PAYLOAD, "Edit too large.");
                let envelope = Envelope { header, sealed };
                ensure!(
                    insert.execute(params![
                        op.to_string(),
                        counter,
                        serde_json::to_vec(&envelope)?
                    ])? == 1,
                    "Edit was not saved."
                );
                pending.push((op, command));
                last = Some(envelope);
            }
        }
        ensure!(reviewed.is_none_or(|approved| approved.len() == pending.len()));
        let envelope = last.context("Empty edit group.")?;
        ensure!(
            tx.execute(
                "UPDATE identity SET counter=? WHERE counter=?",
                params![counter, self.counter]
            )? == 1,
            "Concurrent local writer."
        );
        tx.commit()?;
        // Only a sidebar gesture can be the start of a timing sample. A
        // fast document title may commit before its tab is first visible.
        if let Some((
            op,
            Command::Open { .. }
            | Command::Move { .. }
            | Command::Rename { .. }
            | Command::Close { .. }
            | Command::Grid { .. },
        )) = pending.last()
        {
            mellow_wire::stages::saved(*op);
        }
        self.counter = counter;
        if let Some(replay) = state.before_replay.as_mut() {
            replay.local(&view, &pending);
        }
        state.pending.extend(pending);
        state.overlay = Some(Arc::new(view));
        Ok(envelope)
    }

    pub fn pending(&self) -> Result<Vec<Envelope>> {
        self.pending_after(0, i64::MAX)
    }

    pub(crate) fn pending_after(&self, counter: u64, limit: i64) -> Result<Vec<Envelope>> {
        // A cold start has not authenticated the pending rows on disk yet.
        // Locking again after a successful unlock may finish those uploads.
        if !self.outbox_verified {
            return Ok(vec![]);
        }
        let mut query = self.db.prepare_cached(
            "SELECT envelope FROM journal WHERE seq IS NULL AND local_counter>? ORDER BY local_counter LIMIT ?")?;
        let mut rows = query.query(params![counter, limit])?;
        let mut result = vec![];
        while let Some(row) = rows.next()? {
            result.push(serde_json::from_slice(&row.get::<_, Vec<u8>>(0)?)?);
        }
        Ok(result)
    }

    pub fn pending_count(&self) -> Result<usize> {
        // The unlocked overlay includes any accepted local commands behind
        // a held prefix. Counting it avoids another fallible read after an
        // edit has committed, as well as a scan of a long offline outbox.
        if let Some(state) = &self.state {
            return Ok(state.pending.len());
        }
        if self.held.is_some() {
            return Ok(self.db.query_row(
                "SELECT count(*) FROM journal WHERE local_counter IS NOT NULL AND (seq IS NULL OR seq>?)",
                [self.applied],
                |r| r.get(0),
            )?);
        }
        Ok(self
            .db
            .query_row("SELECT count(*) FROM journal WHERE seq IS NULL", [], |r| {
                r.get(0)
            })?)
    }

    pub fn receipt(&self, op: Id, seq: Seq) -> Result<()> {
        // A receipt alone must never dequeue an edit or move the replay cursor.
        ensure!(
            seq > 0
                && self.db.execute(
                    "UPDATE journal SET receipt=? WHERE op=? AND local_counter IS NOT NULL
            AND (receipt IS NULL OR receipt=?) AND (seq IS NULL OR seq=?)",
                    params![seq, op.to_string(), seq, seq]
                )? == 1,
            "Invalid receipt."
        );
        Ok(())
    }

    pub(crate) fn matches_receipt(&self, op: Id, seq: Seq) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM journal WHERE op=? AND local_counter IS NOT NULL AND (seq=? OR receipt=?))",
            params![op.to_string(),seq,seq],|r|r.get(0))?)
    }

    pub fn check_head(&self, stream: Stream, head: Seq) -> Result<()> {
        ensure!(
            stream == self.binding.stream,
            "The server identity or epoch changed."
        );
        let acknowledged: Seq = self.db.query_row(
            "SELECT COALESCE(MAX(receipt),0) FROM journal WHERE seq IS NULL",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            head >= self.received && head >= acknowledged,
            "The server rolled back."
        );
        Ok(())
    }

    pub fn receive(&mut self, entry: Entry) -> Result<()> {
        self.receive_batch(&[entry])
    }

    /// The socket passes only immediately available entries. Authenticate every
    /// command and persist the entire consecutive prefix before exposing any of it.
    /// A gap or a bad last envelope rolls back the full group.
    pub(crate) fn receive_batch(&mut self, entries: &[Entry]) -> Result<()> {
        self.receive_delivered(entries, Revision::default())
    }

    pub(crate) fn receive_delivered(
        &mut self,
        entries: &[Entry],
        revision: Revision,
    ) -> Result<()> {
        ensure!(self.held.is_none(), "Unverified journal tail.");
        ensure!(
            revision == self.delivery
                || (revision.valid() && revision.number > self.delivery.number),
            "Delivery version moved backwards."
        );
        let tx = self.db.transaction()?;
        let mut received = self.received;
        let mut commands = Vec::with_capacity(entries.len());
        for entry in entries {
            let seq = entry.seq;
            let envelope = &entry.envelope;
            let h = envelope.header;
            check_header(&h, self.binding)?;
            let raw = serde_json::to_vec(envelope)?;
            if seq <= received {
                let previous: Vec<u8> =
                    tx.query_row("SELECT envelope FROM journal WHERE seq=?", [seq], |r| {
                        r.get(0)
                    })?;
                ensure!(raw == previous, "Conflicting delivery.");
                continue;
            }
            ensure!(seq == received + 1, "Noncontiguous delivery.");
            if let Some(state) = &self.state {
                let command = state
                    .key
                    .open::<Command>(("command", h), &envelope.sealed)?;
                commands.push((h, command));
            }
            if h.author == self.binding.device {
                let changed = tx.execute(
                    "UPDATE journal SET seq=? WHERE op=? AND seq IS NULL AND envelope=?
                     AND (receipt IS NULL OR receipt=?)",
                    params![seq, h.op.to_string(), raw, seq],
                )?;
                ensure!(changed == 1, "Unrecognized local operation.");
            } else {
                tx.execute(
                    "INSERT INTO journal(op,seq,envelope) VALUES(?,?,?)",
                    params![h.op.to_string(), seq, raw],
                )?;
            }
            received = seq;
        }
        if received == self.received {
            ensure!(revision == self.delivery, "Changed delivery version.");
            return Ok(());
        }
        if revision != self.delivery {
            transit::record(&tx, revision)?;
        }
        let applied = if let Some(state) = &self.state {
            recovery::save_live(
                &LocalRecords {
                    db: &tx,
                    binding: self.binding,
                    key: &state.key,
                },
                self.binding.device,
                state.view(),
                &state.base.model,
                &state.pending,
                &commands,
                state.before_replay.as_ref(),
            )?;
            received
        } else {
            self.applied
        };
        ensure!(
            tx.execute(
                "UPDATE identity SET received=?,applied=? WHERE received=?",
                params![received, applied, self.received]
            )? == 1,
            "Concurrent receiver."
        );
        tx.commit()?;
        self.received = received;
        self.delivery = revision;
        self.applied = applied;
        if let Some(state) = &mut self.state {
            // Acknowledging an authenticated prefix of our own pending edits
            // moves the base forward without changing the visible projection.
            // Replaying the whole tail per receipt makes a large import quadratic.
            let me = self.binding.device;
            let prefix = commands.len() <= state.pending.len()
                && commands
                    .iter()
                    .zip(&state.pending)
                    .all(|((h, _), (op, _))| h.author == me && h.op == *op);
            if prefix {
                state.pending.drain(..commands.len());
                if state.pending.is_empty() {
                    state.overlay = None;
                }
            } else {
                let accepted: BTreeSet<_> = commands
                    .iter()
                    .filter(|(h, _)| h.author == me)
                    .map(|(h, _)| h.op)
                    .collect();
                if !accepted.is_empty() {
                    state.pending.retain(|(op, _)| !accepted.contains(op));
                }
            }
            for (h, command) in commands {
                state.base.apply(h, command, me);
            }
            if !prefix {
                state.rebuild();
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_model::{HOME, Placement};

    #[test]
    fn replay_batch_is_atomic_with_duplicates_corruption_and_pending_edits() {
        let binding = Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        };
        let key = Key::generate().encode();
        let db = |device| {
            Replica::open(
                Path::new(":memory:"),
                Binding { device, ..binding },
                Key::decode(&key).unwrap(),
            )
            .unwrap()
        };
        let mut a = db(binding.device);
        let mut b = db(Id::new_v4());
        let open = || Command::Open {
            id: Id::new_v4(),
            at: Placement::end(HOME),
            title: "Example".into(),
            url: "https://example.test/".into(),
        };
        let local = Entry {
            seq: 1,
            envelope: a.local(open()).unwrap(),
        };
        let remote = Entry {
            seq: 2,
            envelope: b.local(open()).unwrap(),
        };
        let previous = a.snapshot().unwrap();
        assert!(Arc::ptr_eq(&previous, &a.snapshot().unwrap()));
        let mut bad = remote.clone();
        bad.envelope.sealed.push('x');
        assert!(a.receive_batch(&[local.clone(), bad]).is_err());
        assert_eq!(
            (a.received(), a.applied(), a.pending_count().unwrap()),
            (0, 0, 1)
        );
        assert_eq!(a.view().unwrap().nodes.len(), 1);
        assert!(
            a.receive_batch(&[
                local.clone(),
                Entry {
                    seq: 3,
                    ..remote.clone()
                }
            ])
            .is_err()
        );
        assert_eq!(a.received(), 0);
        let both = [local.clone(), local, remote];
        a.receive_batch(&both).unwrap();
        assert_eq!(
            (a.received(), a.applied(), a.pending_count().unwrap()),
            (2, 2, 0)
        );
        assert_eq!(a.view().unwrap().nodes.len(), 2);
        assert_eq!(previous.nodes.len(), 1);
        let old_base = a.snapshot().unwrap();
        assert!(Arc::ptr_eq(&old_base, &a.snapshot().unwrap()));
        b.lock();
        b.receive_batch(&both).unwrap();
        assert_eq!(
            (b.received(), b.applied(), b.pending_count().unwrap()),
            (2, 0, 0)
        );
        b.unlock(Key::decode(&key).unwrap()).unwrap();
        assert_eq!(a.view(), b.view());
        a.receive(Entry {
            seq: 3,
            envelope: b.local(open()).unwrap(),
        })
        .unwrap();
        assert_eq!(old_base.nodes.len(), 2);
        assert_eq!(a.view().unwrap().nodes.len(), 3);
    }

    fn binding() -> Binding {
        Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        }
    }

    #[test]
    fn offline_review_cannot_create_a_profile_or_read_another_stream() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("offline.sqlite");
        let binding = binding();
        let encoded = Key::generate().encode();
        let read = |b| Replica::read_offline_model(&db, b, Key::decode(&encoded).unwrap());
        assert!(read(binding).is_err());
        assert!(!db.exists());
        let mut writer = Replica::open(&db, binding, Key::decode(&encoded).unwrap()).unwrap();
        let envelope = writer
            .local(Command::CreateSpace {
                id: Id::new_v4(),
                name: "Field journal".into(),
            })
            .unwrap();
        assert_eq!(writer.view().unwrap(), read(binding).unwrap().as_ref());
        assert_eq!(writer.pending_count().unwrap(), 1);
        assert!(
            read(Binding {
                device: Id::new_v4(),
                ..binding
            })
            .is_err()
        );
        assert!(Replica::read_offline_model(&db, binding, Key::generate()).is_err());
        drop(writer);
        let before = std::fs::read(&db).unwrap();
        assert_eq!(read(binding).unwrap().space_order.len(), 1);
        assert_eq!(std::fs::read(&db).unwrap(), before);
        let mut writer = Replica::open(&db, binding, Key::decode(&encoded).unwrap()).unwrap();
        writer.receive(Entry { seq: 1, envelope }).unwrap();
        assert!(read(binding).is_err());
    }

    #[test]
    fn cold_receipt_requires_a_known_journal_and_defers_unverified_uploads() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.sqlite");
        let here = binding();
        let key = Key::generate();
        let duplicate = || Key::decode(&key.encode()).unwrap();
        assert!(Replica::open_locked(&db, here).is_err());
        assert!(!db.exists());
        std::fs::write(&db, []).unwrap();
        assert!(Replica::open_locked(&db, here).is_err());
        assert_eq!(std::fs::metadata(&db).unwrap().len(), 0);

        let mut local = Replica::open(&db, here, duplicate()).unwrap();
        let command = || Command::CreateSpace {
            id: Id::new_v4(),
            name: "Synthetic journal test".into(),
        };
        let pending = local.local(command()).unwrap();
        drop(local);
        let remote = Binding {
            device: Id::new_v4(),
            ..here
        };
        assert!(Replica::open_locked(&db, remote).is_err());
        let mut cold = Replica::open_locked(&db, here).unwrap();
        assert!(cold.view().is_none() && cold.local(command()).is_err());
        let mut peer = Replica::open(Path::new(":memory:"), remote, duplicate()).unwrap();
        let envelope = peer.local(command()).unwrap();
        cold.receive(Entry { seq: 1, envelope }).unwrap();
        assert_eq!(
            (
                cold.received(),
                cold.applied(),
                cold.pending_count().unwrap()
            ),
            (1, 0, 1)
        );
        assert!(cold.unlock(Key::generate()).is_err());
        assert!(cold.pending().unwrap().is_empty() && cold.view().is_none());
        drop(cold);
        let mut again = Replica::open_locked(&db, here).unwrap();
        again.unlock(key).unwrap();
        assert_eq!(again.applied(), 1);
        assert_eq!(again.view().unwrap().spaces.len(), 3);
        again.lock();
        assert_eq!(again.pending().unwrap()[0].header, pending.header);
    }

    #[test]
    fn confirmations_reuse_the_overlay_until_another_writer_intervenes() {
        let binding = binding();
        let key = Key::generate();
        let mut a = Replica::open(
            Path::new(":memory:"),
            binding,
            Key::decode(&key.encode()).unwrap(),
        )
        .unwrap();
        let mut b = Replica::open(
            Path::new(":memory:"),
            Binding {
                device: Id::new_v4(),
                ..binding
            },
            key,
        )
        .unwrap();
        let action = |n| Command::CreateSpace {
            id: Id::from_u128(n),
            name: n.to_string(),
        };
        let first = a.local(action(1)).unwrap();
        let second = a.local(action(2)).unwrap();
        let third = a.local(action(3)).unwrap();
        let remote = b.local(action(4)).unwrap();
        let snapshot = a.snapshot().unwrap();
        a.receive(Entry {
            seq: 1,
            envelope: first,
        })
        .unwrap();
        assert!(Arc::ptr_eq(&snapshot, &a.snapshot().unwrap()));
        a.receive_batch(&[
            Entry {
                seq: 2,
                envelope: remote,
            },
            Entry {
                seq: 3,
                envelope: second,
            },
        ])
        .unwrap();
        assert_eq!(
            a.view().unwrap().space_order,
            [1, 4, 2, 3].map(Id::from_u128)
        );
        assert_eq!(a.pending_count().unwrap(), 1);
        assert!(!Arc::ptr_eq(&snapshot, &a.snapshot().unwrap()));
        let visible = a.snapshot().unwrap();
        a.receive(Entry {
            seq: 4,
            envelope: third,
        })
        .unwrap();
        assert_eq!(a.pending_count().unwrap(), 0);
        assert_eq!(visible.as_ref(), a.view().unwrap());
        assert_eq!(snapshot.space_order, [1, 2, 3].map(Id::from_u128));
    }

    #[test]
    fn references_within_a_local_batch_survive_replay_without_partial_writes() {
        use mellow_model::{Engine, Target};
        let binding = binding();
        let key = Key::generate().encode();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("batch.sqlite");
        let open = || Replica::open(&path, binding, Key::decode(&key).unwrap()).unwrap();
        let id = Id::new_v4();
        let create = || Command::CreateSpace {
            id,
            name: "Field work".into(),
        };
        let engine = |prior| Command::Engine {
            target: Target::Space(id),
            requested: Some(Engine::Gecko),
            prior,
        };
        let mut source = open();
        assert!(
            source
                .local_batch(|_, push| {
                    push(create());
                    push(engine(Id::new_v4()));
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(source.pending_count().unwrap(), 0);
        assert!(source.view().unwrap().space_order.is_empty());
        let last = source
            .local_batch(|_, push| {
                let revision = push(create());
                push(engine(revision));
                Ok(())
            })
            .unwrap();
        assert_eq!(last.header.counter, 2);
        drop(source);
        let reopened = open();
        let value = &reopened.view().unwrap().spaces[&id].engine;
        assert_eq!(value.revision, last.header.op);
        assert_eq!(value.value, Some(Engine::Gecko));
    }

    #[test]
    fn grouped_edits_and_recovery_record_commit_or_roll_back_together() {
        let binding = binding();
        let key = Key::generate().encode();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("group.sqlite");
        let open = || Replica::open(&path, binding, Key::decode(&key).unwrap()).unwrap();
        let tab = |n: u128| Command::Open {
            id: Id::from_u128(10_000 + n),
            at: Placement::end(HOME),
            title: n.to_string(),
            url: format!("https://example.test/{n}"),
        };
        let mut a = open();
        a.local(tab(0)).unwrap();
        a.write_local(10, &"original").unwrap();
        let previous = a.snapshot().unwrap();
        let unchanged = |db: &Replica| {
            assert_eq!(db.pending_count().unwrap(), 1);
            assert_eq!(db.counter, 1);
            assert!(Arc::ptr_eq(&previous, &db.snapshot().unwrap()));
            assert_eq!(db.read_local::<String>(10).unwrap(), "original");
        };
        for commands in [vec![], vec![tab(1), tab(0)]] {
            assert!(
                a.local_group_with(10, |_| Ok((commands, "incomplete")))
                    .is_err()
            );
            unchanged(&a);
        }
        let bundle = |model: &Model| {
            assert_eq!(model.nodes.len(), 1);
            Ok(((1..=97).map(tab).collect(), Some(model.clone())))
        };
        a.db.execute_batch(
            "CREATE TRIGGER reject_late BEFORE INSERT ON journal WHEN NEW.local_counter=91
          BEGIN SELECT RAISE(FAIL,'interrupted'); END",
        )
        .unwrap();
        assert!(a.local_group_with(10, bundle).is_err());
        unchanged(&a);
        a.db.execute_batch("DROP TRIGGER reject_late").unwrap();
        a.lock();
        assert!(a.local_group_with(10, bundle).is_err());
        a.unlock(Key::decode(&key).unwrap()).unwrap();
        let last = a.local_group_with(10, bundle).unwrap();
        assert_eq!(last.header.counter, 98);
        drop(a);
        let mut a = open();
        let mut b = Replica::open(
            Path::new(":memory:"),
            Binding {
                device: Id::new_v4(),
                ..binding
            },
            Key::decode(&key).unwrap(),
        )
        .unwrap();
        assert_eq!(a.last_edit(), Some(last.header.op));
        assert_eq!(
            a.read_local::<Option<Model>>(10).unwrap().as_ref(),
            Some(previous.as_ref())
        );
        assert_eq!(a.view().unwrap().nodes.len(), 98);
        let mut sent = 0;
        while a.pending_count().unwrap() > 0 {
            let entries: Vec<_> = a
                .pending_after(sent, 32)
                .unwrap()
                .into_iter()
                .map(|envelope| {
                    sent += 1;
                    assert_eq!(envelope.header.counter, sent);
                    Entry {
                        seq: sent,
                        envelope,
                    }
                })
                .collect();
            assert!(!entries.is_empty());
            b.receive_batch(&entries).unwrap();
            a.receive_batch(&entries).unwrap();
        }
        assert_eq!(sent, 98);
        assert_eq!(a.view(), b.view());
        assert_eq!(b.read_local::<Option<Model>>(10).unwrap(), None);
        a.view().unwrap().validate().unwrap();
    }

    #[test]
    fn pre_order_checkpoints_recover_space_order_from_the_journal() {
        let binding = Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        };
        let key = Key::generate();
        let mut r = Replica::open(
            Path::new(":memory:"),
            binding,
            Key::decode(&key.encode()).unwrap(),
        )
        .unwrap();
        for (seq, id) in [(1, Id::from_u128(22)), (2, Id::from_u128(11))] {
            let envelope = r.local(Command::NewSpace { id }).unwrap();
            r.receive(Entry { seq, envelope }).unwrap();
        }
        let mut base = serde_json::to_value(&r.state.as_ref().unwrap().base).unwrap();
        base["model"].as_object_mut().unwrap().remove("space_order");
        let sealed = key
            .seal(("base", VERSION, binding, r.applied()), &base)
            .unwrap();
        r.db.execute(
            "INSERT INTO checkpoint VALUES(1,?,?)",
            params![r.applied(), sealed],
        )
        .unwrap();
        let expected = r.snapshot().unwrap();
        r.lock();
        r.unlock(key).unwrap();
        assert_eq!(r.view(), Some(expected.as_ref()));
    }

    #[test]
    fn sqlite_full_preserves_earlier_pending_edit_after_restart() {
        let binding = Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replica.sqlite");
        let key = Key::generate().encode();
        let open = || Replica::open(&path, binding, Key::decode(&key).unwrap()).unwrap();
        let mut replica = open();
        let first = replica
            .local(Command::NewSpace { id: Id::new_v4() })
            .unwrap();
        let expected = replica.snapshot().unwrap();
        let pages: i32 = replica
            .db
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        replica
            .db
            .execute_batch(&format!("PRAGMA max_page_count={pages}"))
            .unwrap();
        let command = Command::Open {
            id: Id::new_v4(),
            at: Placement::end(HOME),
            title: "Large".into(),
            url: format!("https://example.test/{}", "a".repeat(7000)),
        };
        let err = replica.local(command.clone()).unwrap_err();
        assert_eq!(
            err.downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::DiskFull)
        );
        assert_eq!(replica.pending().unwrap(), vec![first.clone()]);
        assert_eq!(replica.view(), Some(expected.as_ref()));
        drop(replica);

        let mut replica = open();
        assert_eq!(replica.pending().unwrap(), vec![first]);
        assert_eq!(replica.view(), Some(expected.as_ref()));
        replica
            .db
            .execute_batch("PRAGMA max_page_count=10000")
            .unwrap();
        assert_eq!(replica.local(command).unwrap().header.counter, 2);
    }

    #[test]
    fn sqlite_full_leaves_no_visible_or_partial_edit() {
        let binding = Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        };
        let mut replica = Replica::open(Path::new(":memory:"), binding, Key::generate()).unwrap();
        let db = &replica.db;
        let pages: i32 = db
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        db.execute_batch(&format!("PRAGMA max_page_count={pages}"))
            .unwrap();
        let command = Command::Open {
            id: Id::new_v4(),
            at: Placement::end(HOME),
            title: "Large".into(),
            url: format!("https://example.test/{}", "a".repeat(7000)),
        };
        let err = replica.local(command.clone()).unwrap_err();
        assert_eq!(
            err.downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::DiskFull)
        );
        assert_eq!(replica.view(), Some(&Model::default()));
        assert!(replica.pending().unwrap().is_empty());
        replica
            .db
            .execute_batch("PRAGMA max_page_count=10000")
            .unwrap();
        assert_eq!(replica.local(command).unwrap().header.counter, 1);
    }
}
