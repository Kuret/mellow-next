//! The ordinary journal and history share the profile writer, encryption
//! boundary and lock lifetime. Neither timeline is part of the other.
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
    }
}

#[derive(Default)]
pub(super) struct Index {
    // All searchable text disappears with Unlocked. Avoid a plaintext SQL
    // index, including in the database's journal and temporary files.
    records: BTreeMap<(i64, Id), (VisitRecord, String)>,
    after: i64,
    ready: bool,
}

impl Index {
    fn insert(&mut self, item: VisitRecord) {
        let search = searchable(&item.title, &item.url);
        self.records.insert((item.micros, item.id), (item, search));
    }

    fn build(&mut self, db: &LocalRecords<'_>) -> Result<()> {
        let mut stmt = db.db.prepare_cached(
            "SELECT rowid, id, sealed FROM visits WHERE rowid>? ORDER BY rowid LIMIT ?",
        )?;
        let mut rows = stmt.query(params![self.after, SLICE])?;
        let mut read = 0;
        while let Some(row) = rows.next()? {
            let item = db.open_visit(row.get(1)?, row.get(2)?)?;
            self.insert(item);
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
    ) -> Vec<VisitRecord> {
        let mut seen = HashSet::new();
        self.records
            .range(..before.unwrap_or((i64::MAX, Id::max())))
            .rev()
            .filter(|(_, (item, text))| {
                query.accepts(text) && (!distinct || seen.insert(item.url.as_str()))
            })
            .take(limit)
            .map(|(_, (item, _))| item.clone())
            .collect()
    }
}

impl LocalRecords<'_> {
    fn open_visit(&self, id: String, sealed: String) -> Result<VisitRecord> {
        let id = id.parse::<Id>()?;
        let item: VisitRecord = self.key.open(("visit", 1, self.binding, id), &sealed)?;
        ensure!(item.id == id);
        Ok(item)
    }

    fn visit(&self, id: Id) -> Result<Option<VisitRecord>> {
        let mut find = self
            .db
            .prepare_cached("SELECT id, sealed FROM visits WHERE id=?")?;
        let pair = find
            .query_row([id.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        pair.map(|(id, sealed)| self.open_visit(id, sealed))
            .transpose()
    }

    fn put_visit(&self, item: &VisitRecord, pending: bool) -> Result<()> {
        item.validate()?;
        let sealed = self.key.seal(("visit", 1, self.binding, item.id), item)?;
        self.db
            .prepare_cached(
                "INSERT INTO visits(id,sealed,pending) VALUES(?,?,?)
             ON CONFLICT(id) DO UPDATE SET sealed=excluded.sealed, pending=excluded.pending",
            )?
            .execute(params![item.id.to_string(), sealed, pending])?;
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

    pub(crate) fn add_visit(&mut self, url: String, title: String, paired: bool) -> Result<Id> {
        let item = self.visit_write(|db, progress| {
            let item = VisitRecord {
                id: Id::new_v4(),
                micros: progress.record(now()?)?,
                url,
                title,
            };
            db.put_visit(&item, paired)?;
            Ok(item)
        })?;
        let id = item.id;
        self.index_change(item);
        Ok(id)
    }

    fn index_change(&mut self, item: VisitRecord) {
        if let Some(state) = self.state.as_mut()
            && (state.visits.ready || state.visits.after != 0)
        {
            state.visits.insert(item);
        }
    }

    pub(crate) fn retitle_visit(&mut self, id: Id, title: String, paired: bool) -> Result<bool> {
        let Some(mut item) = self.records()?.visit(id)? else {
            return Ok(false);
        };
        if item.title == title {
            return Ok(false);
        }
        item.title = title;
        self.records()?.put_visit(&item, paired)?;
        self.index_change(item);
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
        Ok(state
            .visits
            .ready
            .then(|| state.visits.matching(query, before, limit, distinct)))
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
