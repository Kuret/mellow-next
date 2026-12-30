//! Local tab ordering for a held shortcut. The visible selection is a
//! snapshot. Passing over a tab must never open a URL or edit shared state.
use std::collections::{HashMap, HashSet, VecDeque};

const TRACKED: usize = 256;

#[derive(Default)]
pub struct Recents(VecDeque<String>);

impl Recents {
    pub fn remember(&mut self, tab: &str) {
        if tab.is_empty() || self.0.front().is_some_and(|first| first == tab) {
            return;
        }
        self.0.retain(|id| id != tab);
        self.0.push_front(tab.to_owned());
        self.0.truncate(TRACKED);
    }

    pub fn replace(&mut self, tab: &str, draft: &str) {
        if let Some(id) = self.0.iter_mut().find(|id| *id == tab) {
            *id = draft.to_owned();
        }
    }

    /// The caller supplies only the current Space's available choices.
    /// A recovered draft has a fresh local ID and no navigation revision.
    pub fn begin<'a>(
        &self,
        available: impl Iterator<Item = (&'a str, Option<&'a str>)>,
        active: &str,
        reverse: bool,
    ) -> Option<Cycle> {
        let rank: HashMap<_, _> = self
            .0
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i + 1))
            .collect();
        let mut tabs: Vec<_> = available.collect();
        if tabs.is_empty() || (tabs.len() == 1 && tabs[0].0 == active) {
            return None;
        }
        // Sort borrowed entries first. Unseen tabs keep sidebar order,
        // including Essentials and the children of collapsed folders.
        tabs.sort_by_cached_key(|(id, _)| {
            if *id == active {
                0
            } else {
                rank.get(id).copied().unwrap_or(usize::MAX)
            }
        });
        let index = if reverse {
            tabs.len() - 1
        } else {
            usize::from(tabs[0].0 == active)
        };
        Some(Cycle {
            start: active.to_owned(),
            targets: tabs
                .into_iter()
                .map(|(id, revision)| Target {
                    id: id.to_owned(),
                    revision: revision.map(str::to_owned),
                })
                .collect(),
            index,
        })
    }
}

struct Target {
    id: String,
    revision: Option<String>,
}

pub struct Cycle {
    start: String,
    targets: Vec<Target>,
    index: usize,
}

impl Cycle {
    pub fn advance(&mut self, reverse: bool) {
        let count = self.targets.len();
        self.index = (self.index + if reverse { count - 1 } else { 1 }) % count;
    }

    pub fn position(&self) -> (usize, usize) {
        (self.index, self.targets.len())
    }

    pub fn visible(&self, limit: usize) -> impl Iterator<Item = (usize, &str)> {
        let offset = self
            .index
            .saturating_sub(limit / 2)
            .min(self.targets.len().saturating_sub(limit));
        self.targets
            .iter()
            .enumerate()
            .skip(offset)
            .take(limit)
            .map(|(i, target)| (i, target.id.as_str()))
    }

    pub fn includes(&self, id: &str) -> bool {
        self.targets.iter().any(|target| target.id == id)
    }

    pub fn highlighted(&self) -> Option<&str> {
        self.pick(self.index)
    }

    fn pick(&self, index: usize) -> Option<&str> {
        self.targets
            .get(index)
            .map(|target| target.id.as_str())
            .filter(|id| *id != self.start)
    }

    /// Ignore arrivals and reorders while the key is held. Remove tabs
    /// that left this Space or navigated elsewhere. If either endpoint
    /// vanished, cancel rather than fetch a neighbor or a replacement.
    pub fn refresh<'a>(
        &mut self,
        active: &str,
        available: impl Iterator<Item = (&'a str, Option<&'a str>)>,
    ) -> bool {
        if self.start != active {
            return false;
        }
        let current = available.collect::<HashSet<_>>();
        let mut index = None;
        let mut old = 0;
        let mut new = 0;
        self.targets.retain(|target| {
            let present = current.contains(&(target.id.as_str(), target.revision.as_deref()));
            if present {
                if old == self.index {
                    index = Some(new);
                }
                new += 1;
            }
            old += 1;
            present
        });
        if let Some(kept) = index {
            self.index = kept;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items<'a>(ids: &'a [&'a str]) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
        ids.iter().map(|id| (*id, Some("v1")))
    }

    #[test]
    fn current_then_recent_then_sidebar_order() {
        let mut recent = Recents::default();
        for id in ["other-space", "c", "a", "c", "d"] {
            recent.remember(id);
        }
        let mut cycle = recent
            .begin(items(&["e", "b", "c", "a", "d"]), "a", false)
            .unwrap();
        assert_eq!(
            cycle.visible(6).map(|(_, id)| id).collect::<Vec<_>>(),
            ["a", "d", "c", "e", "b"]
        );
        assert_eq!(cycle.pick(cycle.position().0), Some("d"));
        cycle.advance(true);
        assert!(cycle.pick(cycle.position().0).is_none());
        cycle.advance(true);
        assert_eq!(cycle.pick(cycle.position().0), Some("b"));
        assert_eq!(
            cycle.visible(3).map(|(i, _)| i).collect::<Vec<_>>(),
            [2, 3, 4]
        );
        cycle.advance(false);
        assert_eq!(cycle.position(), (0, 5));
    }

    #[test]
    fn from_start_page_or_single_tab() {
        let order = Recents::default();
        assert!(order.begin(items(&[]), "", false).is_none());
        assert!(order.begin(items(&["a"]), "a", true).is_none());
        assert_eq!(
            order
                .begin(items(&["a", "b"]), "", false)
                .unwrap()
                .position(),
            (0, 2)
        );
        assert_eq!(
            order
                .begin(items(&["a", "b"]), "", true)
                .unwrap()
                .position(),
            (1, 2)
        );
    }

    #[test]
    fn refresh_keeps_the_highlight_on_the_same_document_or_cancels() {
        let mut cycle = Recents::default()
            .begin(items(&["a", "b", "c", "d"]), "a", false)
            .unwrap();
        cycle.advance(false);
        assert!(cycle.refresh("a", items(&["e", "d", "c", "a"])));
        assert_eq!(cycle.position(), (1, 3));
        assert_eq!(cycle.pick(1), Some("c"));
        assert!(!cycle.refresh(
            "a",
            [("a", Some("v1")), ("c", Some("v2")), ("d", Some("v1"))].into_iter()
        ));
        let mut cycle = Recents::default()
            .begin(items(&["a", "b"]), "a", false)
            .unwrap();
        assert!(!cycle.refresh("a", items(&["a"])));
        let mut cycle = Recents::default()
            .begin(items(&["a", "b"]), "a", false)
            .unwrap();
        assert!(!cycle.refresh("", items(&["b"])));
    }

    #[test]
    fn peer_close_of_an_essential_candidate_cancels_instead_of_the_old_index() {
        // Essentials are chained in front of Space rows. Recents still win.
        let mut recents = Recents::default();
        recents.remember("ess-mail");
        recents.remember("row-docs");
        let mut cycle = recents
            .begin(
                items(&["ess-mail", "ess-cal", "row-docs", "row-notes"]),
                "row-notes",
                false,
            )
            .unwrap();
        assert_eq!(cycle.highlighted(), Some("row-docs"));
        cycle.advance(false);
        assert_eq!(cycle.highlighted(), Some("ess-mail"));
        assert!(cycle.includes("ess-mail"));

        // Peer reorders Essentials and rows, and parks the candidate first.
        assert!(cycle.refresh(
            "row-notes",
            items(&["ess-mail", "ess-cal", "row-notes", "row-docs"]),
        ));
        assert_eq!(cycle.highlighted(), Some("ess-mail"));

        // Peer closes the highlighted Essential. Index 2 would now be ess-cal.
        assert!(!cycle.refresh(
            "row-notes",
            items(&["ess-cal", "row-notes", "row-docs"]),
        ));
        assert!(!cycle.includes("ess-mail"));
    }

    #[test]
    fn an_editable_copy_retains_its_local_place_without_reusing_the_original_id() {
        let mut order = Recents::default();
        order.remember("site");
        order.replace("site", "draft-1");
        let choices = items(&["site", "a"]).chain([("draft-1", None)]);
        let cycle = order.begin(choices, "a", false).unwrap();
        assert_eq!(cycle.pick(1), Some("draft-1"));
    }
}
