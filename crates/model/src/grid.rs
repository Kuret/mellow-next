mod resize;
use crate::{Conflict, Id, Model, Parent, Revision};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum Pane {
    Tab {
        pane: Id,
        tab: Id,
    },
    Split {
        divider: Id,
        axis: Axis,
        first_percent: u8,
        first: Box<Pane>,
        second: Box<Pane>,
    },
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub space: Id,
    pub revision: Revision,
    pub tree: Pane,
}

impl Pane {
    pub fn visit(&self, visit: &mut impl FnMut(Id)) {
        match self {
            Self::Tab { tab, .. } => visit(*tab),
            Self::Split { first, second, .. } => {
                first.visit(visit);
                second.visit(visit);
            }
        }
    }

    pub fn contains(&self, id: Id) -> bool {
        match self {
            Self::Tab { tab, .. } => *tab == id,
            Self::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Replace a leaf with a new pair without changing any existing IDs.
    /// The caller allocates the IDs once, before the operation is sent.
    pub fn split(&mut self, target: Id, added: Id, axis: Axis, divider: Id, pane: Id) -> bool {
        match self {
            Self::Tab { tab, .. } if *tab == target => {
                *self = Self::Split {
                    divider,
                    axis,
                    first_percent: 50,
                    first: Box::new(self.clone()),
                    second: Box::new(Self::Tab { pane, tab: added }),
                };
                true
            }
            Self::Tab { .. } => false,
            Self::Split { first, second, .. } => {
                first.split(target, added, axis, divider, pane)
                    || second.split(target, added, axis, divider, pane)
            }
        }
    }

    /// Change one divider by stable ID without reordering or replacing its panes.
    pub fn set_divider(&mut self, id: Id, percent: u8, direction: Axis) -> bool {
        let Self::Split {
            divider,
            first_percent,
            axis,
            first,
            second,
        } = self
        else {
            return false;
        };
        if *divider == id {
            *first_percent = percent;
            *axis = direction;
            true
        } else {
            first.set_divider(id, percent, direction) || second.set_divider(id, percent, direction)
        }
    }

    /// Take one tab out of the layout. Its sibling takes over the parent's
    /// area, and every other pane, divider and percentage stays as it was.
    /// `None` means that no pane would remain.
    pub fn detach(self, tab: Id) -> Option<Self> {
        self.prune(&[tab].into())
    }

    fn prune(self, removed: &BTreeSet<Id>) -> Option<Self> {
        match self {
            Self::Tab { tab, .. } => (!removed.contains(&tab)).then_some(self),
            Self::Split {
                divider,
                axis,
                first_percent,
                first,
                second,
            } => match (first.prune(removed), second.prune(removed)) {
                (Some(a), Some(b)) => Some(Self::Split {
                    divider,
                    axis,
                    first_percent,
                    first: Box::new(a),
                    second: Box::new(b),
                }),
                (a, b) => a.or(b),
            },
        }
    }

    fn valid(&self, ids: &mut BTreeSet<Id>, tabs: &mut BTreeSet<Id>, depth: u8) -> bool {
        if depth > 24 {
            return false;
        }
        match self {
            Self::Tab { pane, tab } => !pane.is_nil() && ids.insert(*pane) && tabs.insert(*tab),
            Self::Split {
                divider,
                first_percent,
                first,
                second,
                ..
            } => {
                !divider.is_nil()
                    && ids.insert(*divider)
                    && (1..=99).contains(first_percent)
                    && first.valid(ids, tabs, depth + 1)
                    && second.valid(ids, tabs, depth + 1)
            }
        }
    }
}

impl Model {
    /// Validate a proposed layout without changing the model or its revisions.
    pub fn check_grid(&self, id: Id, space: Id, tree: &Pane) -> Result<(), Conflict> {
        let mut tabs = BTreeSet::new();
        if !matches!(tree, Pane::Split { .. })
            || !tree.valid(&mut BTreeSet::new(), &mut tabs, 0)
            || tabs.iter().any(|tab| {
                self.tab(*tab).is_none()
                    || self.space_of(*tab) != Some(space)
                    || self.nodes[tab].parent.value == Parent::Essentials
            })
            || self
                .grids
                .iter()
                .any(|(other, g)| *other != id && tabs.iter().any(|t| g.tree.contains(*t)))
        {
            return Err(Conflict::InvalidGrid);
        }
        Ok(())
    }

    pub(crate) fn prune_grids(&mut self, removed: &BTreeSet<Id>, revision: Revision) {
        self.grids.retain(|id, grid| {
            if !removed.iter().any(|id| grid.tree.contains(*id)) {
                return true;
            }
            if let Some(tree @ Pane::Split { .. }) = grid.tree.clone().prune(removed) {
                grid.tree = tree;
                grid.revision = revision;
                true
            } else {
                self.closed.insert(*id);
                false
            }
        });
    }

    pub(crate) fn subtree(&self, id: Id) -> BTreeSet<Id> {
        let mut result = BTreeSet::new();
        let mut stack = vec![id];
        while let Some(node) = stack.pop() {
            if result.insert(node) {
                stack.extend(self.children(Parent::Folder(node)));
            }
        }
        result
    }
}
/// A comparison is one edit. It has no new URL field, so replay can only
/// copy the precise committed navigation the user selected.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    pub source: Id,
    pub navigation: Revision,
    pub space: Id,
    pub copy: Id,
    #[serde(flatten, with = "crate::engine::wire::comparison")]
    pub engine: crate::Engine,
    pub grid: Id,
    pub prior: Option<Revision>,
    pub divider: Id,
    pub original_pane: Id,
    pub new_pane: Id,
    pub axis: Axis,
}

impl Model {
    pub(crate) fn compare(&mut self, pair: &Comparison, rev: Revision) -> Result<(), Conflict> {
        use crate::{Field, Item, Placement, Tab};
        self.unused(pair.copy)?;
        let source = self.tab(pair.source).ok_or(Conflict::Missing)?;
        let node = &self.nodes[&pair.source];
        let parent = node.parent.value;
        if parent == Parent::Essentials || pair.copy == pair.grid {
            return Err(Conflict::InvalidGrid);
        }
        if source.url.revision != pair.navigation || self.space_of(pair.source) != Some(pair.space)
        {
            return Err(Conflict::Stale);
        }
        let current = self
            .grids
            .iter()
            .find(|(_, g)| g.tree.contains(pair.source));
        let mut tree = match current {
            Some((id, g)) if *id == pair.grid && Some(g.revision) == pair.prior => g.tree.clone(),
            None if pair.prior.is_none() => {
                self.unused(pair.grid)?;
                Pane::Tab {
                    tab: pair.source,
                    pane: pair.original_pane,
                }
            }
            _ => return Err(Conflict::Stale),
        };
        // All previous leaves have already been checked, and the new ID is
        // unused. Check depth and duplicate dividers before touching the list.
        if !tree.split(
            pair.source,
            pair.copy,
            pair.axis,
            pair.divider,
            pair.new_pane,
        ) || !tree.valid(&mut BTreeSet::new(), &mut BTreeSet::new(), 0)
        {
            return Err(Conflict::InvalidGrid);
        }
        let title = node.title.value.clone();
        let other = Item::Tab(Tab {
            page_title: source.page_title.clone(),
            renamed: source.renamed,
            url: Field::new(source.url.value.clone(), rev),
            engine: Field::new(Some(pair.engine), rev),
        });
        self.insert(
            pair.copy,
            Placement {
                space: pair.space,
                parent,
                before: None,
                after: Some(pair.source),
            },
            &title,
            other,
            rev,
        )?;
        self.grids.insert(
            pair.grid,
            Grid {
                space: pair.space,
                revision: rev,
                tree,
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(n: u128) -> Pane {
        Pane::Tab {
            pane: Id::from_u128(n + 100),
            tab: Id::from_u128(n),
        }
    }

    fn join(n: u128, axis: Axis, first_percent: u8, first: Pane, second: Pane) -> Pane {
        Pane::Split {
            divider: Id::from_u128(n + 200),
            axis,
            first_percent,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    #[test]
    fn detaching_a_leaf_collapses_only_its_own_branch() {
        let inner = join(2, Axis::Vertical, 30, leaf(2), leaf(3));
        let right = join(3, Axis::Horizontal, 70, inner.clone(), leaf(4));
        let tree = join(1, Axis::Horizontal, 40, leaf(1), right.clone());
        let tab = Id::from_u128;
        assert_eq!(
            tree.clone().detach(tab(2)),
            Some(join(
                1,
                Axis::Horizontal,
                40,
                leaf(1),
                join(3, Axis::Horizontal, 70, leaf(3), leaf(4)),
            ))
        );
        assert_eq!(
            tree.clone().detach(tab(4)),
            Some(join(1, Axis::Horizontal, 40, leaf(1), inner))
        );
        assert_eq!(tree.clone().detach(tab(1)), Some(right));
        assert_eq!(tree.clone().detach(tab(9)), Some(tree));
    }

    #[test]
    fn detaching_from_a_pair_leaves_one_leaf_and_then_nothing() {
        let pair = join(1, Axis::Vertical, 25, leaf(1), leaf(2));
        assert_eq!(pair.clone().detach(Id::from_u128(1)), Some(leaf(2)));
        assert_eq!(pair.detach(Id::from_u128(2)), Some(leaf(1)));
        assert_eq!(leaf(1).detach(Id::from_u128(1)), None);
    }
}
