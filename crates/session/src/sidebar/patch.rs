//! Project only the changed rows across the mobile bridge. A cursor is
//! local to one shell snapshot. Losing it just requests a complete view.
//! The index uses weak references so it can't hold a closed page alive.
use super::{Row, Sidebar, project};
use crate::Session;
use mellow_model::{Axis, Engine, HOME, Id, Node, Parent};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

/// Copy a contiguous run of the previous sidebar into the new one.
/// Both positions refer to the regular list, excluding Essentials.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Record)]
pub struct RowRun {
    pub start: u32,
    pub previous: u32,
    pub count: u32,
}

/// The metadata and Essentials in `fresh` are complete. Fill the gaps
/// between runs with its rows, in order, then append any remaining rows.
#[derive(Debug, uniffi::Record)]
pub struct SidebarPatch {
    pub fresh: Sidebar,
    pub runs: Vec<RowRun>,
}

// All fields affecting a row that do not belong to its own node. Moving
// a folder can change every descendant's depth or engine preference.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Appearance {
    pub depth: u32,
    pub recovered: bool,
    pub requested: Option<Engine>,
    pub position: Option<(Id, u32, Axis, u8)>,
}

struct Source {
    node: Weak<Node>,
    at: u32,
    look: Appearance,
}

#[derive(Default)]
pub(crate) struct Index {
    cursor: String,
    space: Id,
    rows: HashMap<Id, Source>,
}

pub(super) struct Changes {
    prior: Index,
    next: Index,
    runs: Vec<RowRun>,
}

impl Changes {
    fn new(index: Index, selected: Id, cursor: &str) -> Self {
        let prior = if !cursor.is_empty() && index.space == selected && index.cursor == cursor {
            index
        } else {
            Index::default()
        };
        let next = Index {
            space: selected,
            cursor: Id::new_v4().simple().to_string(),
            rows: HashMap::with_capacity(prior.rows.len()),
        };
        Self {
            prior,
            next,
            runs: vec![],
        }
    }

    pub(super) fn kept(&mut self, id: Id, node: &Arc<Node>, look: Appearance) -> bool {
        let at = self.next.rows.len() as u32;
        let weak = Arc::downgrade(node);
        let same = self
            .prior
            .rows
            .get(&id)
            .filter(|row| row.look == look && Weak::ptr_eq(&row.node, &weak));
        self.next.rows.insert(
            id,
            Source {
                node: weak,
                at,
                look,
            },
        );
        let Some(old) = same else { return false };
        if let Some(run) = self.runs.last_mut()
            && at == run.start + run.count
            && old.at == run.previous + run.count
        {
            run.count += 1;
        } else {
            self.runs.push(RowRun {
                start: at,
                previous: old.at,
                count: 1,
            });
        }
        true
    }
}

#[uniffi::export]
impl Session {
    pub fn workspace_patch(&self, space: String, cursor: String) -> SidebarPatch {
        self.page_workspace_patch(space, cursor, None)
    }

    /// Keep a displayed page selected when a peer files it in a different
    /// Space. A shared Essential has no preferred Space. A move across an
    /// isolation boundary creates a new tab in a different stream.
    pub fn page_workspace_patch(
        &self,
        space: String,
        cursor: String,
        page: Option<String>,
    ) -> SidebarPatch {
        let selected = space.parse().unwrap_or(HOME);
        // Expiry can lock the client and clear this index. Check it before
        // entering the mutex; read the current snapshot inside the mutex.
        let allowed = !self.is_protected() || self.protected_active();
        let mut index = self.sidebar_index.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = self.snapshot_for_access(allowed);
        let previous = std::mem::take(&mut *index);
        let Some(model) = snapshot.model.as_ref() else {
            let fresh = super::sidebar(&snapshot, self.paired, selected);
            return SidebarPatch {
                fresh,
                runs: vec![],
            };
        };
        let selected = page
            .and_then(|id| id.parse().ok())
            .filter(|id| {
                model.nodes.get(id).is_some_and(|node| {
                    node.tab().is_some() && node.parent.value != Parent::Essentials
                })
            })
            .and_then(|id| model.space_of(id))
            .unwrap_or(selected);
        let global = if self.vault.is_some() {
            self.inherited_engine()
        } else {
            model.global.value
        };
        let mut changes = Changes::new(previous, selected, &cursor);
        let mut fresh = project(&snapshot, self.paired, selected, global, Some(&mut changes));
        fresh.cursor = changes.next.cursor.clone();
        *index = changes.next;
        SidebarPatch {
            fresh,
            runs: changes.runs,
        }
    }
}

impl SidebarPatch {
    fn materialize(self, mut old: Vec<Row>) -> Sidebar {
        let Self { mut fresh, runs } = self;
        if runs.is_empty() {
            return fresh;
        }
        if let [
            RowRun {
                start: 0,
                previous: 0,
                count,
            },
        ] = runs.as_slice()
        {
            old.truncate(*count as usize);
            old.append(&mut fresh.rows);
            fresh.rows = old;
            return fresh;
        }
        let count = runs.iter().map(|r| r.count as usize).sum::<usize>();
        let mut rows = Vec::with_capacity(fresh.rows.len() + count);
        let mut inserted = fresh.rows.into_iter();
        for run in runs {
            let gap = run.start as usize - rows.len();
            rows.extend(inserted.by_ref().take(gap));
            let start = run.previous as usize;
            rows.extend(
                old[start..start + run.count as usize]
                    .iter_mut()
                    .map(std::mem::take),
            );
        }
        rows.extend(inserted);
        fresh.rows = rows;
        fresh
    }
}

impl Session {
    /// Apply to the same unmodified view that supplied the cursor.
    pub fn refresh_workspace(&self, side: &mut Sidebar) {
        self.refresh_page_workspace(side, None);
    }

    pub fn refresh_page_workspace(&self, side: &mut Sidebar, page: Option<String>) {
        let patch = self.page_workspace_patch(
            side.space_id.clone(),
            std::mem::take(&mut side.cursor),
            page,
        );
        *side = patch.materialize(std::mem::take(&mut side.rows));
    }
}
#[cfg(test)]
mod tests;
