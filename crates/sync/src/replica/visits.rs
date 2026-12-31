//! The ordinary journal and history share the profile writer, encryption
//! boundary and lock lifetime. Neither timeline is part of the other.
#[cfg(test)]
mod load;
mod stream;
use super::{Id, LocalRecords, OptionalExtension, Replica, Revision, Seq, params};
use crate::{VisitQuery, VisitRecord, visits::searchable};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    ops::RangeInclusive,
    time::{SystemTime, UNIX_EPOCH},
};

const PROGRESS: u32 = 46;
const SLICE: usize = 64;

#[derive(Default, Serialize, Deserialize)]
struct Progress {
    received: Seq,
    // Hide an unfinished replay from search. A later clear in the same
    // backlog may have already removed those visits on other devices.
    verified: Seq,
    #[serde(default)]
    tip: Option<[u8; 32]>,
    delivery: Revision,
    counter: u64,
    /// Largest timestamp assigned here, and largest observed anywhere.
    local: i64,
    latest: i64,
    /// Clear wins over older visits, even if they arrive after a reconnect.
    /// No client needs an unbounded set of deleted URLs to enforce this.
    cleared: i64,
    send_clear: bool,
    sweep: Option<i64>,
}

fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_micros()
        .try_into()?)
}

impl Progress {
    fn record(&mut self, now: i64) -> Result<i64> {
        // Keep distinct visits in order through a clock correction. A
        // locally observed clear always precedes the next local visit.
        self.local = now.max(
            self.local
                .max(self.cleared)
                .checked_add(1)
                .context("Invalid time.")?,
        );
        self.latest = self.latest.max(self.local);
        Ok(self.local)
    }

    fn clear(&mut self, now: i64, paired: bool) {
        self.cleared = now.max(self.latest).max(self.cleared);
        self.send_clear = paired;
        self.sweep = None;
    }
}

#[derive(Default)]
pub(super) struct Index {
    // All searchable text disappears with Unlocked. Avoid a plaintext SQL
    // index, including in the database's journal and temporary files.
    records: BTreeMap<(i64, Id), (VisitRecord, String, Seq)>,
    after: i64,
    ready: bool,
}

impl Index {
    fn insert(&mut self, item: VisitRecord, received: Seq) {
        let search = searchable(&item.title, &item.url);
        self.records
            .insert((item.micros, item.id), (item, search, received));
    }

    fn build(&mut self, db: &LocalRecords<'_>) -> Result<()> {
        let mut stmt = db.db.prepare_cached(
            "SELECT rowid, id, sealed, received FROM visits WHERE rowid>? ORDER BY rowid LIMIT ?",
        )?;
        let mut rows = stmt.query(params![self.after, SLICE])?;
        let mut read = 0;
        while let Some(row) = rows.next()? {
            let seq = row.get(3)?;
            let item = db.open_visit(row.get(1)?, row.get(2)?, seq)?;
            self.insert(item, seq);
            self.after = row.get(0)?;
            read += 1;
        }
        self.ready = read < SLICE;
        Ok(())
    }

    fn matching(
        &self,
        query: &VisitQuery,
        before: Option<(i64, Id)>,
        limit: usize,
        distinct: bool,
        progress: &Progress,
    ) -> Vec<VisitRecord> {
        let mut seen = HashSet::new();
        self.records
            .range(..before.unwrap_or((i64::MAX, Id::max())))
            .rev()
            .filter(|(_, (item, text, seq))| {
                *seq <= progress.verified
                    && item.micros > progress.cleared
                    && query.accepts(text)
                    && (!distinct || seen.insert(item.url.as_str()))
            })
            .take(limit)
            .map(|(_, (item, _, _))| item.clone())
            .collect()
    }
}

impl LocalRecords<'_> {
    fn open_visit(&self, id: String, sealed: String, seq: Seq) -> Result<VisitRecord> {
        let id = id.parse::<Id>()?;
        let item: VisitRecord = self
            .key
            .open(("visit", 1, self.binding, id, seq), &sealed)?;
        ensure!(item.id == id);
        Ok(item)
    }

    fn visit(&self, id: Id) -> Result<Option<VisitRecord>> {
        let mut find = self
            .db
            .prepare_cached("SELECT id, sealed, received FROM visits WHERE id=?")?;
        let pair = find
            .query_row([id.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        pair.map(|(id, sealed, seq)| self.open_visit(id, sealed, seq))
            .transpose()
    }

    fn put_visit(&self, item: &VisitRecord, pending: bool, seq: Seq) -> Result<()> {
        item.validate()?;
        let sealed = self
            .key
            .seal(("visit", 1, self.binding, item.id, seq), item)?;
        self.db
            .prepare_cached(
                "INSERT INTO visits(id,sealed,pending,received) VALUES(?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET sealed=excluded.sealed, pending=excluded.pending, received=excluded.received",
            )?
            .execute(params![item.id.to_string(), sealed, pending, seq])?;
        Ok(())
    }
}

impl Replica {
    fn visit_write<T>(
        &mut self,
        change: impl FnOnce(&LocalRecords<'_>, &mut Progress) -> Result<T>,
    ) -> Result<T> {
        let key = &self.state.as_ref().context("Locked.")?.key;
        let tx = self.db.transaction()?;
        let db = LocalRecords {
            db: &tx,
            binding: self.binding,
            key,
        };
        let mut progress = db.read(PROGRESS)?;
        let result = change(&db, &mut progress)?;
        db.write(PROGRESS, &progress)?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn visit_time(&self) -> Result<i64> {
        self.read_local::<Progress>(PROGRESS)?.record(now()?)
    }

    pub(crate) fn add_visit(&mut self, url: String, title: String, paired: bool) -> Result<Id> {
        self.add_visit_at(url, title, paired, None)?
            .context("Visit not recorded.")
    }

    pub(crate) fn add_visit_at(
        &mut self,
        url: String,
        title: String,
        paired: bool,
        started: Option<i64>,
    ) -> Result<Option<Id>> {
        let item = self.visit_write(|db, progress| {
            let micros = match started {
                Some(at) if at <= progress.cleared => return Ok(None),
                Some(at) => {
                    // A faster tab may have finished first. Keep both visits
                    // in the order they were opened.
                    progress.local = progress.local.max(at);
                    progress.latest = progress.latest.max(at);
                    at
                }
                None => progress.record(now()?)?,
            };
            let item = VisitRecord {
                id: Id::new_v4(),
                micros,
                url,
                title,
            };
            db.put_visit(&item, paired, 0)?;
            Ok(Some(item))
        })?;
        let Some(item) = item else { return Ok(None) };
        let id = item.id;
        self.index_change(item, 0);
        Ok(Some(id))
    }

    fn index_change(&mut self, item: VisitRecord, seq: Seq) {
        if let Some(state) = self.state.as_mut()
            && (state.visits.ready || state.visits.after != 0)
        {
            state.visits.insert(item, seq);
        }
    }

    pub(crate) fn retitle_visit(&mut self, id: Id, title: String, paired: bool) -> Result<bool> {
        let Some(mut item) = self.records()?.visit(id)? else {
            return Ok(false);
        };
        if item.title == title || item.micros <= self.read_local::<Progress>(PROGRESS)?.cleared {
            return Ok(false);
        }
        item.title = title;
        self.records()?.put_visit(&item, paired, 0)?;
        self.index_change(item, 0);
        Ok(true)
    }

    pub(crate) fn clear_visits(&mut self, slots: RangeInclusive<u32>, paired: bool) -> Result<()> {
        self.visit_write(|db, progress| {
            db.db.execute("DELETE FROM visits", [])?;
            db.db.execute(
                "DELETE FROM local_state WHERE slot BETWEEN ? AND ?",
                params![slots.start(), slots.end()],
            )?;
            progress.clear(now()?, paired);
            Ok(())
        })?;
        self.state.as_mut().context("Locked.")?.visits = Index::default();
        Ok(())
    }

    pub(crate) fn visit_page(
        &mut self,
        query: &VisitQuery,
        before: Option<(i64, Id)>,
        limit: usize,
        distinct: bool,
    ) -> Result<Option<Vec<VisitRecord>>> {
        let state = self.state.as_mut().context("Locked.")?;
        if !state.visits.ready {
            state.visits.build(&LocalRecords {
                db: &self.db,
                binding: self.binding,
                key: &state.key,
            })?;
        }
        if !state.visits.ready {
            return Ok(None);
        }
        let progress = self.read_local::<Progress>(PROGRESS)?;
        Ok(Some(
            self.state
                .as_ref()
                .context("Locked.")?
                .visits
                .matching(query, before, limit, distinct, &progress),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Binding, Key};
    use mellow_wire::Stream;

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

    fn search(
        db: &mut Replica,
        text: &str,
        before: Option<(i64, Id)>,
        distinct: bool,
    ) -> Result<Vec<VisitRecord>> {
        let q = VisitQuery::new(text);
        loop {
            if let Some(results) = db.visit_page(&q, before, 100, distinct)? {
                return Ok(results);
            }
        }
    }

    #[test]
    fn repeat_visits_are_searchable_after_reopen_without_an_unsealed_disk_index() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("store.sqlite");
        let key = Key::generate().encode();
        let identity = binding();
        let open = || Replica::open(&path, identity, Key::decode(&key)?);
        let mut db = open()?;
        let url = "https://bluebell.test/trail".to_owned();
        let first = db.add_visit(url.clone(), "Hill walk".into(), false)?;
        let second = db.add_visit(url.clone(), "Hillside walk".into(), false)?;
        assert_ne!(first, second);
        for n in 0..300 {
            db.add_visit(format!("https://ridge.test/{n}"), "Oak trail".into(), false)?;
        }
        let query = VisitQuery::new("trail");
        assert!(db.visit_page(&query, None, 4, false)?.is_none());
        assert!(db.retitle_visit(first, "Hillside café".into(), false)?);
        let results = search(&mut db, "BLUEBELL hill", None, false)?;
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].id, second);
        assert_eq!(results[1].id, first);
        assert_eq!(
            search(&mut db, "cafe\u{301} trail", None, false)?[0].id,
            first
        );
        assert_eq!(search(&mut db, "hill", None, true)?, results[..1]);
        assert_eq!(db.pending_count()?, 0);
        db.lock();
        assert!(search(&mut db, "", None, false).is_err());
        assert!(db.add_visit(url.clone(), "Tea".into(), false).is_err());
        assert!(db.clear_visits(2..=35, false).is_err());
        drop(db);
        let mut db = open()?;
        let mut all = search(&mut db, "", None, false)?;
        assert_eq!(all.len(), 100);
        let newer = db.add_visit("https://lake.test/".into(), "Swimming".into(), false)?;
        while let Some(last) = all.last() {
            let page = search(&mut db, "", Some((last.micros, last.id)), false)?;
            if page.is_empty() {
                break;
            }
            all.extend(page);
        }
        assert_eq!(all.len(), 302);
        assert_eq!(all[300..], results);
        assert!(!all.iter().any(|v| v.id == newer));
        assert!(all.windows(2).all(|pair| pair[0].micros > pair[1].micros));
        for file in std::fs::read_dir(dir.path())? {
            let bytes = std::fs::read(file?.path())?;
            for marker in ["bluebell", "Hillside", "ridge.test", "Oak trail"] {
                assert!(!bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
            }
        }
        db.write_local(2, &vec![url])?;
        db.write_local(36, &"keep")?;
        db.clear_visits(2..=35, false)?;
        assert!(!db.retitle_visit(first, "Late".into(), false)?);
        assert!(db.read_local::<Vec<String>>(2)?.is_empty());
        assert_eq!(db.read_local::<String>(36)?, "keep");
        assert!(search(&mut db, "", None, false)?.is_empty());
        drop(db);
        assert!(search(&mut open()?, "", None, false)?.is_empty());
        Ok(())
    }

    #[test]
    fn lost_receipts_retry_exactly_once_and_never_resurrect_a_cleared_visit() -> Result<()> {
        use crate::devices::KeyHistory;
        use mellow_wire::{Entry, Stop};
        let dir = tempfile::tempdir()?;
        let key = Key::generate().encode();
        let a = binding();
        let b = Binding {
            device: Id::new_v4(),
            ..a
        };
        let origin = || Replica::open(&dir.path().join("a"), a, Key::decode(&key)?);
        let other = || Replica::open(&dir.path().join("b"), b, Key::decode(&key)?);
        let keys = KeyHistory::default();
        let mut writer = origin()?;
        let mut reader = other()?;
        let addr = "https://birch.test/".to_owned();
        let id = writer.add_visit(addr.clone(), "First".into(), true)?;
        let first = Entry {
            seq: 1,
            envelope: writer.visit_upload(&keys)?.unwrap(),
        };
        drop(writer);
        let mut writer = origin()?;
        assert_eq!(writer.visit_upload(&keys)?.unwrap(), first.envelope);
        writer.retitle_visit(id, "Final".into(), true)?;
        let apply = |db: &mut Replica, e: &Entry, ready| {
            db.receive_visits(&mut [e.clone()], &keys, ready).unwrap()
        };
        apply(&mut writer, &first, true);
        assert!(writer.visit_pending()?);
        let title = Entry {
            seq: 2,
            envelope: writer.visit_upload(&keys)?.unwrap(),
        };
        assert_eq!(title.envelope.header.counter, 2);
        apply(&mut reader, &first, false);
        assert!(search(&mut reader, "", None, false)?.is_empty());
        drop(reader);
        let mut reader = other()?;
        assert!(search(&mut reader, "", None, false)?.is_empty());
        let mut swapped = first.clone();
        swapped.envelope.header.op = Id::new_v4();
        assert_eq!(
            reader.receive_visits(&mut [swapped], &keys, false),
            Err(Stop::Rollback)
        );
        assert_eq!(reader.visit_position()?.1, 1);
        apply(&mut reader, &first, false);
        apply(&mut reader, &title, false);
        assert!(search(&mut reader, "", None, false)?.is_empty());
        assert!(reader.visit_head(2)?);
        let page = search(&mut reader, "", None, false)?;
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].title, "Final");
        writer.clear_visits(2..=3, true)?;
        assert_eq!(writer.visit_upload(&keys)?.unwrap(), title.envelope);
        apply(&mut writer, &title, true);
        assert!(search(&mut writer, "", None, false)?.is_empty());
        let clear = Entry {
            seq: 3,
            envelope: writer.visit_upload(&keys)?.unwrap(),
        };
        apply(&mut writer, &clear, true);
        apply(&mut reader, &clear, true);
        assert!(!writer.visit_pending()?);
        assert!(search(&mut reader, "", None, false)?.is_empty());
        assert!(!writer.retitle_visit(id, "Late".into(), true)?);
        let fresh = writer.add_visit(addr, "New".into(), true)?;
        let next = Entry {
            seq: 4,
            envelope: writer.visit_upload(&keys)?.unwrap(),
        };
        apply(&mut reader, &next, true);
        assert_eq!(search(&mut reader, "", None, false)?[0].id, fresh);
        Ok(())
    }

    #[test]
    fn a_clock_correction_cannot_bury_a_new_visit_under_a_clear() -> Result<()> {
        let mut progress = Progress::default();
        assert_eq!(progress.record(20)?, 20);
        assert_eq!(progress.record(19)?, 21);
        progress.latest = 400;
        progress.clear(12, true);
        assert_eq!(progress.cleared, 400);
        assert_eq!(progress.record(12)?, 401);
        Ok(())
    }
}
