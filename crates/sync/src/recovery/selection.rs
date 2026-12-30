//! Reconstruct a reviewed close from the tabs that this device actually saw.
//! Each member still commits on its own. Until the last one arrives it can
//! be restored individually, including after a restart or an interrupted replay.
use super::{ClosedTab, Header, Id, Model, Placement};
use mellow_model::{CloseGroup, Parent};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Member {
    author: Id,
    start: u64,
    group: CloseGroup,
}

impl Member {
    pub(crate) fn from_close(h: &Header, group: Option<CloseGroup>) -> Option<Self> {
        let group = group?;
        let start = h.counter.checked_sub(group.index.into())?;
        (start > 0
            && group.count >= 2
            && group.index < group.count
            && !group.first.is_nil()
            && (group.index == 0) == (group.first == h.op))
            .then_some(Self {
                author: h.author,
                start,
                group,
            })
    }

    pub(crate) fn covered_by(self, counter: impl FnOnce(Id) -> Option<u64>) -> bool {
        self.start > 0
            && self.group.count >= 2
            && self.group.index < self.group.count
            && !self.group.first.is_nil()
            && counter(self.author).is_some_and(|last| {
                self.start
                    .checked_add(self.group.index.into())
                    .is_some_and(|end| end <= last)
            })
    }

    fn matches(self, other: Self) -> bool {
        self.author == other.author
            && self.start == other.start
            && self.group.first == other.group.first
            && self.group.count == other.group.count
    }

    pub(super) fn includes(self, tab: &ClosedTab) -> bool {
        tab.incoming.is_some_and(|other| self.matches(other))
    }

    pub(super) fn save(
        self,
        mut tab: ClosedTab,
        id: Id,
        model: &Model,
        stack: &mut Vec<ClosedTab>,
    ) {
        if self.group.index != 0
            && !stack.iter().any(|entry| {
                entry.incoming.is_some_and(|prev| {
                    self.matches(prev) && prev.group.index.checked_add(1) == Some(self.group.index)
                })
            })
        {
            // A new tab closed while we were asleep, an earlier individual
            // undo or a cleared history can leave a hole in the selection.
            tab.push(stack);
            return;
        }
        tab.incoming = Some(self);
        tab.original = Some(id);
        // Keep the first view of each split. Subsequent commits may have
        // already removed panes and collapsed branches.
        if !stack.iter().any(|entry| {
            self.includes(entry) && entry.split.as_ref().is_some_and(|tree| tree.contains(id))
        }) {
            tab.split = model
                .grids
                .values()
                .find(|grid| grid.tree.contains(id))
                .map(|grid| grid.tree.clone());
        }
        stack.insert(0, tab);
        if self.group.index + 1 == self.group.count {
            self.finish(stack);
        }
        ClosedTab::trim(stack);
    }

    fn finish(self, stack: &mut Vec<ClosedTab>) {
        let items: Vec<_> = stack
            .iter()
            .rev()
            .filter(|item| self.includes(item))
            .collect();
        if items.len() != self.group.count as usize
            || items
                .iter()
                .enumerate()
                .any(|(i, item)| item.incoming.is_none_or(|m| m.group.index as usize != i))
        {
            return;
        }
        let Some(order) = sidebar_order(&items) else {
            return;
        };
        let mut batch: Vec<_> = stack
            .extract_if(.., |item| self.includes(item))
            .map(Some)
            .collect();
        batch.reverse();
        let all: BTreeSet<_> = batch
            .iter()
            .flatten()
            .filter_map(|tab| tab.original)
            .collect();
        let mut restored = BTreeSet::new();
        let group = Id::new_v4();
        let mut saved = Vec::with_capacity(batch.len());
        for (i, at) in order {
            let mut item = batch[i].take().unwrap();
            item.incoming = None;
            item.group = Some(group);
            item.at = at;
            // Do not claim a pane from an incomplete or competing layout.
            item.split = item.split.filter(|tree| {
                let mut complete = true;
                tree.visit(&mut |id| complete &= all.contains(&id) && !restored.contains(&id));
                if complete {
                    tree.visit(&mut |id| {
                        restored.insert(id);
                    });
                }
                complete
            });
            saved.push(item);
        }
        stack.splice(0..0, saved);
    }
}

// A different tab order on this device is legitimate. Invert the closes
// from last to first, filling gaps in later placements where the sibling
// had already disappeared. Then walk each run from its first local tab.
fn sidebar_order(items: &[&ClosedTab]) -> Option<Vec<(usize, Placement)>> {
    let mut indices = BTreeMap::new();
    let mut space = None;
    let mut at = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        if indices.insert(item.original?, i).is_some() {
            return None;
        }
        if item.at.parent != Parent::Essentials
            && *space.get_or_insert(item.at.space) != item.at.space
        {
            return None;
        }
        at.push(item.at);
    }
    let index = |id: Option<Id>| id.and_then(|id| indices.get(&id).copied());
    for i in (0..at.len()).rev() {
        if let Some(next) = index(at[i].before)
            && next > i
        {
            at[next].after = items[i].original;
        }
        if let Some(prev) = index(at[i].after)
            && prev > i
        {
            at[prev].before = items[i].original;
        }
    }
    let mut order = Vec::with_capacity(at.len());
    for first in 0..at.len() {
        if index(at[first].after).is_some() {
            continue;
        }
        let mut current = first;
        loop {
            order.push((current, at[current]));
            let Some(next) = index(at[current].before) else {
                break;
            };
            if at[current].parent != at[next].parent || index(at[next].after) != Some(current) {
                return None;
            }
            current = next;
        }
    }
    (order.len() == at.len()).then_some(order)
}
#[cfg(test)]
mod tests {
    use super::*;
    use mellow_model::{Command, HOME};

    #[test]
    fn sidebar_anchors_survive_every_order_and_delivery_boundary_for_five_tabs() {
        let ids: [Id; 7] = std::array::from_fn(|i| Id::from_u128(i as u128 + 1));
        let mut start = Model::default();
        for id in ids {
            let cmd = Command::Open {
                id,
                title: "Test".into(),
                url: "https://example.test/".into(),
                at: Placement::end(HOME),
            };
            start.apply(Id::new_v4(), &cmd).unwrap();
        }
        let mut sequence = ids[1..6].to_vec();
        let mut cases = 0;
        permutations(&mut sequence, 0, &mut |sent| {
            for cuts in 0..16 {
                let mut model = start.clone();
                let mut items = Vec::new();
                let mut batch = 0;
                for (i, &id) in sent.iter().enumerate() {
                    let mut tab = ClosedTab::from_model(&model, id).unwrap();
                    tab.original = Some(id);
                    items.push(tab);
                    if cuts & (1 << i) != 0 {
                        for &done in &sent[batch..=i] {
                            model.apply(Id::new_v4(), &Command::close(done)).unwrap();
                        }
                        batch = i + 1;
                    }
                }
                let refs: Vec<_> = items.iter().collect();
                let result = sidebar_order(&refs).unwrap_or_else(|| panic!("{sent:?} cuts {cuts}"));
                for (j, (index, at)) in result.into_iter().enumerate() {
                    assert_eq!(sent[index], ids[j + 1]);
                    assert_eq!(at.after, Some(ids[j]));
                    assert_eq!(at.before, Some(ids[j + 2]));
                }
                cases += 1;
            }
        });
        assert_eq!(cases, 1920);
    }

    fn permutations(ids: &mut [Id], n: usize, check: &mut impl FnMut(&[Id])) {
        if n == ids.len() {
            check(ids);
        }
        for i in n..ids.len() {
            ids.swap(i, n);
            permutations(ids, n + 1, check);
            ids.swap(i, n);
        }
    }
}
