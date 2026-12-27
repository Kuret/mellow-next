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
    pub(crate) fn check_grid(&self, id: Id, space: Id, tree: &Pane) -> Result<(), Conflict> {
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
