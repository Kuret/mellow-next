//! Ordinary visits have their own encrypted log. They never enter the
//! sidebar model, its checkpoints or the list of closed tabs.
use crate::{Client, Key};
use anyhow::{Result, ensure};
use mellow_wire::{Envelope, Header, Id, MAX_PAYLOAD, VERSION};
use serde::{Deserialize, Serialize};
use std::{
    ops::RangeInclusive,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use unicode_normalization::UnicodeNormalization;

#[derive(Default)]
pub(crate) struct Signal {
    revision: AtomicU64,
    local_clears: AtomicU64,
    pub(crate) outgoing: tokio::sync::Notify,
    pub(crate) online: AtomicBool,
    pub(crate) paused: AtomicBool,
}

impl Signal {
    pub(crate) fn changed(&self) {
        self.revision.fetch_add(1, Ordering::Release);
    }

    fn edited(&self) {
        self.changed();
        self.outgoing.notify_one();
    }
}

/// Captured when a local document commits, before its subresources finish.
/// A pending visit never needs a plaintext or provisional row on disk.
pub struct VisitStart {
    scope: tokio::sync::watch::Receiver<()>,
    local_clears: u64,
    micros: i64,
}

pub struct VisitQuery(Vec<String>);

pub(super) fn searchable(title: &str, url: &str) -> String {
    format!("{title} {url}")
        .nfkc()
        .collect::<String>()
        .to_lowercase()
}

impl VisitQuery {
    pub fn new(query: &str) -> Self {
        Self(
            searchable(query, "")
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        )
    }

    pub fn matches(&self, title: &str, url: &str) -> bool {
        self.accepts(&searchable(title, url))
    }

    pub(super) fn accepts(&self, text: &str) -> bool {
        self.0.iter().all(|word| text.contains(word))
    }
}

impl Client {
    pub fn visits_connected(&self) -> bool {
        self.shared.visits.online.load(Ordering::Acquire)
    }

    pub fn visits_paused(&self) -> bool {
        self.shared.visits.paused.load(Ordering::Acquire)
    }

    pub fn visits_pending(&self) -> Result<bool> {
        ensure!(self.shared.parent.is_none());
        self.shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?
            .visit_pending()
    }

    pub fn visit_revision(&self) -> u64 {
        self.shared.visits.revision.load(Ordering::Acquire)
    }

    /// Invalidate readers of a child session's device-only visit list.
    pub fn local_visits_changed(&self) {
        self.shared.visits.changed();
    }

    pub fn record_visit(&self, url: String, title: String) -> Result<Id> {
        ensure!(self.shared.parent.is_none());
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        let id = db.add_visit(url, title, self.visit_task.get().is_some())?;
        self.shared.visits.edited();
        Ok(id)
    }

    pub fn begin_visit(&self) -> Result<VisitStart> {
        ensure!(self.shared.parent.is_none());
        let db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        Ok(VisitStart {
            scope: self.edit_scope(),
            local_clears: self.shared.visits.local_clears.load(Ordering::Acquire),
            micros: db.visit_time()?,
        })
    }

    pub fn finish_visit(
        &self,
        start: VisitStart,
        url: String,
        title: String,
    ) -> Result<Option<Id>> {
        ensure!(self.shared.parent.is_none());
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        // A local clear must always win, even if the device clock went
        // backwards during the load. Remote clears use the visit's time.
        if !start.scope.same_channel(&self.edit_scope())
            || start.scope.has_changed()?
            || self.shared.visits.local_clears.load(Ordering::Acquire) != start.local_clears
        {
            return Ok(None);
        }
        let id = db.add_visit_at(
            url,
            title,
            self.visit_task.get().is_some(),
            Some(start.micros),
        )?;
        if id.is_some() {
            self.shared.visits.edited();
        }
        Ok(id)
    }

    pub fn retitle_visit(&self, id: Id, title: String) -> Result<()> {
        ensure!(self.shared.parent.is_none());
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        if db.retitle_visit(id, title, self.visit_task.get().is_some())? {
            self.shared.visits.edited();
        }
        Ok(())
    }

    pub fn clear_visits(&self, also_local: RangeInclusive<u32>) -> Result<()> {
        ensure!(self.shared.parent.is_none());
        let mut db = self
            .shared
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
        db.clear_visits(also_local, self.visit_task.get().is_some())?;
        self.shared
            .visits
            .local_clears
            .fetch_add(1, Ordering::Release);
        self.shared.visits.edited();
        Ok(())
    }

    /// Read the encrypted index in short slices. Don't hold the sidebar
    /// writer for a full cold search, and stop if the user locks the vault.
    pub fn visits(
        &self,
        query: &VisitQuery,
        before: Option<(i64, Id)>,
        limit: usize,
        distinct: bool,
    ) -> Result<Vec<VisitRecord>> {
        ensure!(self.shared.parent.is_none() && limit <= 250);
        let scope = self.edit_scope();
        loop {
            let mut db = self
                .shared
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Storage unavailable."))?;
            ensure!(!scope.has_changed()?);
            if let Some(page) = db.visit_page(query, before, limit, distinct)? {
                return Ok(page);
            }
            drop(db);
            std::thread::yield_now();
        }
    }
}

pub(crate) const BATCH: usize = 32;
// Times are UTC microseconds. Leave space for a delivery wrapper after a
// device rotation, including when a long title needs JSON escaping.
const END: i64 = 253_402_300_800_000_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VisitRecord {
    pub id: Id,
    pub micros: i64,
    pub url: String,
    pub title: String,
}

impl VisitRecord {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(!self.id.is_nil() && (1..END).contains(&self.micros));
        ensure!(self.title.len() <= 1024 && !self.title.chars().any(char::is_control));
        ensure!(!mellow_address::contains_device_code(&self.title));
        ensure!(mellow_address::parse_web(&self.url).is_some_and(|url| url.as_str() == self.url));
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum VisitEdit {
    Add(Vec<VisitRecord>),
    Clear { through: i64 },
}

impl VisitEdit {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Clear { through } => ensure!((1..END).contains(through)),
            Self::Add(batch) => {
                ensure!((1..=BATCH).contains(&batch.len()));
                for (i, item) in batch.iter().enumerate() {
                    item.validate()?;
                    ensure!(!batch[..i].iter().any(|other| other.id == item.id));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn seal(&self, key: &Key, header: Header) -> Result<Envelope> {
        self.validate()?;
        let sealed = key.seal(("visits", 1, header), self)?;
        ensure!(sealed.len() <= MAX_PAYLOAD / 2);
        Ok(Envelope { header, sealed })
    }

    pub(crate) fn open(key: &Key, item: &Envelope) -> Result<Self> {
        let header = item.header;
        ensure!(header.version == VERSION && header.counter != 0);
        ensure!(!header.author.is_nil() && !header.op.is_nil());
        let edit: Self = key.open(("visits", 1, header), &item.sealed)?;
        edit.validate()?;
        Ok(edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::Stream;

    #[test]
    fn only_the_same_vault_and_profile_can_replay_a_visit() -> Result<()> {
        let root = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let vault = Key::generate();
        let (stream, key) = vault.visit_stream(root)?;
        let (again, reader) = Key::decode(&vault.encode())?.visit_stream(root)?;
        assert_eq!(stream, again);
        assert_ne!(stream.scope, root.scope);
        let header = Header {
            stream,
            version: VERSION,
            author: Id::new_v4(),
            counter: 1,
            op: Id::new_v4(),
        };
        let item = VisitRecord {
            id: Id::new_v4(),
            micros: 123,
            url: "https://orchard.test/".into(),
            title: "Pear trees".into(),
        };
        let edit = VisitEdit::Add(vec![item.clone()]);
        let mut envelope = edit.seal(&key, header)?;
        assert_eq!(VisitEdit::open(&reader, &envelope)?, edit);
        assert!(VisitEdit::open(&vault, &envelope).is_err());
        let (other, wrong) = vault.visit_stream(Stream {
            epoch: Id::new_v4(),
            ..root
        })?;
        assert_ne!(stream, other);
        assert!(VisitEdit::open(&wrong, &envelope).is_err());
        envelope.header.op = Id::new_v4();
        assert!(VisitEdit::open(&reader, &envelope).is_err());
        assert!(
            VisitEdit::Add(vec![item.clone(), item.clone()])
                .seal(&key, header)
                .is_err()
        );
        for url in [
            "file:///tmp/x",
            "https://one:two@site.test/",
            "https://host.test/MELLOW-LINK-V1:abc",
        ] {
            assert!(
                VisitRecord {
                    url: url.into(),
                    ..item.clone()
                }
                .validate()
                .is_err()
            );
        }
        Ok(())
    }
}
