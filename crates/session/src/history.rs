//! Ordinary visits live in a separate encrypted log. Isolated sessions
//! keep their original, local list, as do pre-upgrade entries with no dates.
use crate::{LabError, Recent, Session, navigation::clean_title};
use mellow_address::{contains_device_code, page};
use mellow_model::Id;
use mellow_sync::{VisitQuery, VisitRecord, VisitStart};
use std::collections::HashSet;

const HISTORY: u32 = 2;
const LOCAL_LIMIT: usize = 250;

pub(super) enum PendingVisit {
    Ordinary(VisitStart),
    Local,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct HistoryVisit {
    pub id: String,
    pub title: String,
    pub url: String,
    pub host: String,
    /// Unix milliseconds, or zero for the old undated entries.
    pub visited_ms: i64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, uniffi::Record)]
pub struct HistoryPage {
    pub entries: Vec<HistoryVisit>,
    /// Exclusive position in this query. An empty string ends the list.
    pub next: String,
}

enum Position {
    Timeline(Option<(i64, Id)>),
    Earlier(usize),
}

impl Position {
    fn parse(value: &str) -> Option<Self> {
        if value.is_empty() {
            return Some(Self::Timeline(None));
        }
        let (at, id) = value.split_once('/')?;
        if at == "local" {
            return Some(Self::Earlier(id.parse().ok()?));
        }
        Some(Self::Timeline(Some((at.parse().ok()?, id.parse().ok()?))))
    }
}

fn recent(item: VisitRecord) -> Option<Recent> {
    let host = page(&item.url)?.host;
    Some(Recent {
        title: item.title,
        url: item.url,
        host,
    })
}

impl Session {
    fn earlier(&self) -> Vec<Recent> {
        self.client.read_local(HISTORY).unwrap_or_default()
    }

    pub(super) fn begin_page(&self) -> Result<Option<PendingVisit>, LabError> {
        self.require_unlocked()?;
        if !self.preferences().remember_history {
            return Ok(None);
        }
        if self.is_isolated() {
            return Ok(Some(PendingVisit::Local));
        }
        let start = self.client.begin_visit().map_err(|_| LabError::Save)?;
        Ok(Some(PendingVisit::Ordinary(start)))
    }

    fn record_page(&self, url: &str, title: &str) -> Result<Option<Id>, LabError> {
        let Some(start) = self.begin_page()? else {
            return Ok(None);
        };
        self.finish_page(start, url, title)
    }

    pub(super) fn finish_page(
        &self,
        start: PendingVisit,
        url: &str,
        title: &str,
    ) -> Result<Option<Id>, LabError> {
        self.require_unlocked()?;
        if !self.preferences().remember_history {
            return Ok(None);
        }
        let entry = page(url).ok_or(LabError::Address)?;
        let mut title = clean_title(title);
        if title.is_empty() || contains_device_code(&title) {
            title = entry.host.clone();
        }
        if let PendingVisit::Ordinary(start) = start {
            return self
                .client
                .finish_visit(start, entry.url, title)
                .map_err(|_| LabError::Save);
        }
        if !self.is_isolated() {
            return Ok(None);
        }
        self.client
            .update_local(HISTORY, |history: &mut Vec<Recent>| {
                history.retain(|e| e.url != entry.url);
                history.insert(
                    0,
                    Recent {
                        title,
                        url: entry.url,
                        host: entry.host,
                    },
                );
                history.truncate(LOCAL_LIMIT);
            })
            .map_err(|_| LabError::Save)?;
        self.client.local_visits_changed();
        Ok(None)
    }

    pub(super) fn retitle_page(&self, id: Id, title: &str) {
        let title = clean_title(title);
        if !self.is_isolated()
            && !title.is_empty()
            && !contains_device_code(&title)
            && self.preferences().remember_history
        {
            let _ = self.client.retitle_visit(id, title);
        }
    }

    fn visits_page(
        &self,
        query: &VisitQuery,
        position: Position,
        limit: usize,
    ) -> Option<HistoryPage> {
        let mut entries = Vec::new();
        let mut next = String::new();
        let offset = match position {
            Position::Timeline(before) if !self.is_isolated() => {
                let rows = self.client.visits(query, before, limit + 1, false).ok()?;
                for item in rows {
                    if entries.len() == limit {
                        return Some(HistoryPage { entries, next });
                    }
                    next = format!("{}/{}", item.micros, item.id);
                    let id = item.id.to_string();
                    let visited_ms = item.micros / 1000;
                    let Recent { title, url, host } = recent(item)?;
                    entries.push(HistoryVisit {
                        id,
                        title,
                        url,
                        host,
                        visited_ms,
                    });
                }
                0
            }
            Position::Timeline(_) => 0,
            Position::Earlier(i) => i,
        };

        // These entries have neither a reliable time nor an author. Never
        // backdate them or turn opening a new version into a bulk upload.
        for (i, row) in self.earlier().into_iter().enumerate().skip(offset) {
            if !query.matches(&row.title, &row.url) {
                continue;
            }
            if entries.len() == limit {
                return Some(HistoryPage {
                    entries,
                    next: format!("local/{i}"),
                });
            }
            entries.push(HistoryVisit {
                id: format!("local/{i}"),
                title: row.title,
                url: row.url,
                host: row.host,
                visited_ms: 0,
            });
        }
        Some(HistoryPage {
            entries,
            next: String::new(),
        })
    }
}

#[uniffi::export]
impl Session {
    /// A caller with only a sidebar row can record it after a successful load.
    pub fn remember_visit(&self, tab: String, expected: String) -> Result<(), LabError> {
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        let revision: Id = expected.parse().map_err(|_| LabError::Changed)?;
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        if let Some(t) = model.tab(id)
            && t.url.revision == revision
        {
            self.record_page(&t.url.value, model.label(id).unwrap_or_default())?;
        }
        Ok(())
    }

    pub fn history_revision(&self) -> u64 {
        if self.require_unlocked().is_err() {
            return 0;
        }
        self.client.visit_revision()
    }

    pub fn history_page(&self, query: String, before: String, limit: u32) -> HistoryPage {
        let scope = self.client.edit_scope();
        if limit == 0 || self.require_unlocked().is_err() {
            return HistoryPage::default();
        }
        Position::parse(&before)
            .and_then(|position| {
                self.visits_page(&VisitQuery::new(&query), position, limit.min(100) as usize)
            })
            .filter(|_| matches!(scope.has_changed(), Ok(false)) && self.require_unlocked().is_ok())
            .unwrap_or_default()
    }

    /// The timeline retains every visit. Address completion offers each
    /// matching destination once, in order of its most recent matching visit.
    pub fn history_suggestions(&self, query: String, limit: u32) -> Vec<Recent> {
        let scope = self.client.edit_scope();
        if limit == 0 || self.require_unlocked().is_err() {
            return vec![];
        }
        let size = (limit as usize).min(LOCAL_LIMIT);
        let query = VisitQuery::new(&query);
        let mut results: Vec<_> = if self.is_isolated() {
            vec![]
        } else {
            let Ok(page) = self.client.visits(&query, None, size, true) else {
                return vec![];
            };
            page.into_iter().filter_map(recent).collect()
        };
        if results.len() < size {
            let mut seen: HashSet<_> = results.iter().map(|e| e.url.clone()).collect();
            results.extend(
                self.earlier()
                    .into_iter()
                    .filter(|e| query.matches(&e.title, &e.url) && seen.insert(e.url.clone()))
                    .take(size - results.len()),
            );
        }
        if !matches!(scope.has_changed(), Ok(false)) || self.require_unlocked().is_err() {
            return vec![];
        }
        results
    }

    pub fn recent(&self) -> Vec<Recent> {
        self.history_suggestions(String::new(), LOCAL_LIMIT as u32)
    }

    pub fn clear_history(&self) -> Result<(), LabError> {
        self.require_unlocked()?;
        let slots = HISTORY..=crate::icons::LAST_SLOT;
        if self.is_isolated() {
            self.client
                .forget_local(slots)
                .map_err(|_| LabError::Save)?;
            self.client.local_visits_changed();
            Ok(())
        } else {
            self.client.clear_visits(slots).map_err(|_| LabError::Save)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peers::{paired, wait_for};

    fn old(url: &str) -> Recent {
        Recent {
            url: url.to_owned(),
            title: "Morning hike".into(),
            host: "fells.test".into(),
        }
    }

    #[test]
    fn pages_cross_the_undated_boundary_without_uploading_old_sites() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, server, a, b) = paired(dir.path());
        let shared = "https://fells.test/1";
        let earlier = "https://fells.test/2";
        a.client
            .update_local(HISTORY, |rows: &mut Vec<Recent>| {
                *rows = vec![old(shared), old(earlier)]
            })
            .unwrap();
        b.client
            .update_local(HISTORY, |rows: &mut Vec<Recent>| {
                *rows = vec![old("https://fells.test/3")]
            })
            .unwrap();
        let mut expected = vec![];
        for _ in 0..3 {
            expected.push(
                a.record_page(shared, "Morning hike")
                    .unwrap()
                    .unwrap()
                    .to_string(),
            );
        }
        let find =
            |s: &Session, cursor: &str| s.history_page("MORNING fells".into(), cursor.into(), 2);
        let first = find(&a, "");
        let second = find(&a, &first.next);
        let third = find(&a, &second.next);
        assert_eq!(first.entries.len(), 2);
        assert_eq!(second.entries.len(), 2);
        assert_eq!(third.entries.len(), 1);
        assert!(third.next.is_empty());
        assert_eq!(second.entries[0].id, expected[0]);
        assert_eq!(second.entries[1].visited_ms, 0);
        assert_eq!(third.entries[0].url, earlier);
        assert!(find(&a, "invalid").entries.is_empty());
        assert_eq!(a.recent().len(), 2);
        wait_for("the three timestamped visits", || {
            let page = b.history_page("".into(), "".into(), 50);
            page.entries.len() == 4
                && page
                    .entries
                    .iter()
                    .take(3)
                    .map(|row| &row.id)
                    .eq(expected.iter().rev())
        });
        assert!(b.history_suggestions("fells.test/2".into(), 1).is_empty());
        assert_eq!(a.sidebar().sequence, 0);
        let mut preferences = b.preferences();
        preferences.remember_history = false;
        b.save_preferences(preferences).unwrap();
        assert_eq!(b.record_page(earlier, "A hike").unwrap(), None);
        a.clear_history().unwrap();
        wait_for("remote clear preserves only local legacy entries", || {
            let page = find(&b, "");
            page.entries.len() == 1
                && page.entries[0].url.ends_with("/3")
                && page.entries[0].visited_ms == 0
        });
        assert!(a.recent().is_empty());
        assert_eq!(b.sidebar().sequence, 0);
        server.abort();
    }

    #[test]
    fn search_and_paging_reach_past_the_suggestion_cache() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Session::desktop(dir.path(), None).unwrap();
        let s = open();
        let first = "https://wood.example/january";
        s.record_page(first, "Wild roses").unwrap();
        for n in 0..301 {
            s.record_page(&format!("https://orchard.example/{n}"), "Quarterly notes")
                .unwrap();
        }
        assert_eq!(s.recent().len(), 250);
        drop(s);
        let s = open();
        assert_eq!(
            s.history_suggestions("ROSES january".into(), 1)[0].url,
            first
        );
        let mut cursor = String::new();
        let mut all = HashSet::new();
        loop {
            let page = s.history_page(String::new(), cursor, 100);
            for row in page.entries {
                assert!(all.insert(row.id));
            }
            cursor = page.next;
            if cursor.is_empty() {
                break;
            }
        }
        assert_eq!(all.len(), 302);
        let newer = s.history_page("".into(), "".into(), 3);
        s.record_page("https://orchard.example/new", "New").unwrap();
        let next = s.history_page("".into(), newer.next, 3);
        assert!(next.entries[0].url.ends_with("/297"));
        s.lock().unwrap();
        assert!(s.history_page("".into(), "".into(), 1).entries.is_empty());
        assert!(s.history_suggestions("roses".into(), 5).is_empty());
    }
}
