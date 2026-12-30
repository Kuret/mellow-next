//! Device-local undo uses the last visible address in this encrypted stream.
//! Only this device keeps the undo stack and the addresses it lost during replay.
pub mod reviews;
#[cfg(test)]
mod seat_tests;
mod selection;
use crate::records::LocalRecords;
use anyhow::{Context, Result, ensure};
use mellow_model::{Command, Engine, Id, Model, Pane, Placement};
use mellow_wire::Header;
pub(crate) use selection::Member;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

pub const CLOSED: u32 = 3;
const KEEP: usize = 30;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ClosedTab {
    pub title: String,
    pub url: String,
    pub renamed: bool,
    pub engine: Option<Engine>,
    pub at: Placement,
    #[serde(default)]
    pub token: Option<Id>,
    #[serde(default)]
    pub displaced: bool,
    /// Each device assigns its own undo ID after seeing a complete group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Id>,
    /// Store an original split on its first member while the group arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Pane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    incoming: Option<Member>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seat: Option<Seat>,
}

/// The split one tab left when it closed on its own, as this device saw it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Seat {
    #[serde(default)]
    grid: Id,
    tree: Pane,
    /// A pair ends with its tab and leaves no layout to compare. Only the
    /// exact tombstones of that close show that its sibling stayed alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alone: Option<Id>,
}

fn tombstones(tab: Id, closed: &BTreeSet<Id>) -> Id {
    let bytes: Vec<u8> = closed.iter().flat_map(|id| id.into_bytes()).collect();
    Id::new_v5(&tab, &bytes)
}

/// Put a restored tab where the old one was. Its pane and the divider that
/// collapsed with it get new IDs. Every other pane and divider keeps its own.
fn rebind(tree: &mut Pane, old: Id, fresh: Id) -> Option<Id> {
    let Pane::Split {
        divider,
        first,
        second,
        ..
    } = tree
    else {
        return None;
    };
    let mut seated = false;
    let mut roots = [Id::nil(); 2];
    for (root, side) in roots.iter_mut().zip([first, second]) {
        *root = match &mut **side {
            Pane::Tab { pane, tab } if *tab == old => {
                seated = true;
                *tab = fresh;
                *pane = Id::new_v5(&fresh, b"restored-pane-v1");
                *pane
            }
            Pane::Tab { pane, .. } => *pane,
            Pane::Split { divider, .. } => *divider,
        };
    }
    if seated {
        *divider = Id::new_v5(&roots[0], roots[1].as_bytes());
        return Some(*divider);
    }
    let Pane::Split { first, second, .. } = tree else {
        return None;
    };
    rebind(first, old, fresh)
        .or_else(|| rebind(second, old, fresh))
        .map(|_| root(tree))
}

fn root(tree: &Pane) -> Id {
    match tree {
        Pane::Tab { pane, .. } => *pane,
        Pane::Split { divider, .. } => *divider,
    }
}

impl ClosedTab {
    pub fn from_model(model: &Model, id: Id) -> Option<Self> {
        let node = model.nodes.get(&id)?;
        let tab = node.tab()?;
        let parent = node.parent.value;
        let siblings = model.children(parent);
        let i = siblings.iter().position(|v| *v == id)?;
        Some(Self {
            at: Placement {
                parent,
                space: model.space_of(id)?,
                before: siblings.get(i + 1).copied(),
                after: i.checked_sub(1).map(|p| siblings[p]),
            },
            engine: tab.engine.value,
            // The same version of a closed tab has one undo identity, even
            // when two clients were offline. Use revisions, never URL bytes
            // or automatic page titles. Keep different local edits recoverable.
            token: Some(uuid::Uuid::new_v5(
                &id,
                [
                    *tab.url.revision.as_bytes(),
                    *tab.engine.revision.as_bytes(),
                    *node.title.revision.as_bytes(),
                ]
                .as_flattened(),
            )),
            displaced: false,
            group: None,
            original: Some(id),
            split: None,
            incoming: None,
            seat: None,
            renamed: tab.renamed,
            title: model.label(id).unwrap_or_default().to_owned(),
            url: tab.url.value.clone(),
        })
    }

    /// Remember the split around a tab that closes on its own. A selection
    /// keeps its own record of the splits it closed in full.
    pub fn seated(mut self, model: &Model) -> Self {
        let Some(id) = self.original else {
            return self;
        };
        self.seat = model
            .grids
            .iter()
            .find(|(_, grid)| grid.tree.contains(id))
            .map(|(grid, found)| {
                let pair = matches!(found.tree.clone().detach(id), Some(Pane::Tab { .. }));
                Seat {
                    grid: *grid,
                    tree: found.tree.clone(),
                    alone: pair.then(|| {
                        let mut closed = model.closed.clone();
                        closed.extend([id, *grid]);
                        tombstones(id, &closed)
                    }),
                }
            });
        self
    }

    /// The layout command that puts the restored tab back in its pane, only
    /// while every other pane, divider and size is exactly as the close left
    /// it. Never guess from the tabs alone, and never replace a changed split.
    pub fn reseat(&self, model: &Model, fresh: Id) -> Option<Command> {
        let seat = self.seat.as_ref()?;
        let old = self.original?;
        let space = self.at.space;
        let mut tree = seat.tree.clone();
        let top = rebind(&mut tree, old, fresh)?;
        let (id, prior) = match seat.tree.clone().detach(old)? {
            rest @ Pane::Split { .. } => {
                let grid = model.grids.get(&seat.grid)?;
                (grid.space == space && grid.tree == rest)
                    .then_some((seat.grid, Some(grid.revision)))?
            }
            Pane::Tab { tab, .. } => {
                if seat.alone != Some(tombstones(old, &model.closed))
                    || model.space_of(tab) != Some(space)
                    || model.grids.values().any(|grid| grid.tree.contains(tab))
                {
                    return None;
                }
                (Id::new_v5(&top, b"restored-grid-v1"), None)
            }
        };
        Some(Command::Grid {
            id,
            space,
            prior,
            tree: Some(tree),
        })
    }

    /// A restored tab must never reuse the original ID. Offline addresses
    /// and legacy entries are independent local copies, with fresh IDs.
    pub fn restored_id(&self) -> Option<Id> {
        let token = self.token?;
        (!self.displaced && token.get_version_num() == 5)
            .then(|| uuid::Uuid::new_v5(&token, b"restored-tab-v1"))
    }

    /// A snapshot can skip the reopen command, so inspect the IDs in the
    /// projection (including tombstones). Remove only an exact restore of
    /// our version. An offline destination remains a separate choice.
    pub fn retain_unrestored(model: &Model, list: &mut Vec<Self>) {
        let mut replacements = BTreeMap::new();
        list.retain(|entry| {
            let Some(id) = entry.restored_id() else {
                return true;
            };
            if model.tab(id).is_none() && !model.closed.contains(&id) {
                return true;
            }
            if let Some(old) = entry.original {
                replacements.insert(old, id);
            }
            false
        });
        Self::update_neighbors(list, &replacements);
    }

    /// Keep a partially restored selection in order on every device. Split
    /// membership still refers to the old IDs, so a separate undo cannot
    /// pull a live tab back into a split that has already closed.
    pub fn update_neighbors(list: &mut [Self], replacements: &BTreeMap<Id, Id>) {
        for entry in list {
            for id in [&mut entry.at.before, &mut entry.at.after]
                .into_iter()
                .flatten()
            {
                if let Some(&next) = replacements.get(id) {
                    *id = next;
                }
            }
        }
    }

    pub fn push(self, list: &mut Vec<Self>) {
        list.insert(0, self);
        Self::trim(list);
    }

    fn trim(list: &mut Vec<Self>) {
        // Keep 30 recent records, extending the boundary to avoid splitting
        // a single undo. At most one group can extend beyond the boundary.
        let mut keep = KEEP;
        if let Some(group) = list.get(keep - 1).and_then(|entry| entry.group) {
            keep += list[keep..]
                .iter()
                .take_while(|entry| entry.group == Some(group))
                .count();
        } else if let Some(incoming) = list.get(keep - 1).and_then(|entry| entry.incoming) {
            keep += list[keep..]
                .iter()
                .take_while(|entry| incoming.includes(entry))
                .count();
        }
        list.truncate(keep);
    }

    // A peer can have longer local URLs than the device that reviewed the
    // close. A group that overflows our encrypted slot must not block all
    // future delivery. Restore individual entries at the retention boundary.
    // Authentication, disk and other failures still roll the receipt back.
    fn save_peer_undo(records: &LocalRecords<'_>, mut stack: Vec<Self>) -> Result<()> {
        if let Some(sealed) = records.try_seal(CLOSED, &stack)? {
            return LocalRecords::write_sealed(records.db, CLOSED, &sealed);
        }
        let cut = stack.get(KEEP).and_then(|item| item.group);
        stack.truncate(KEEP);
        for item in &mut stack {
            if item.incoming.is_some() || (cut.is_some() && item.group == cut) {
                item.incoming = None;
                item.group = None;
                item.original = None;
                item.split = None;
            }
        }
        records.write(CLOSED, &stack)
    }

    pub(crate) fn push_selection(model: &Model, tabs: &[Id], list: &mut Vec<Self>) -> Result<()> {
        ensure!(tabs.len() > 1, "Expected several tabs.");
        Self::retain_unrestored(model, list);
        let group = Id::new_v4();
        let mut positions = BTreeMap::new();
        let mut batch = Vec::with_capacity(tabs.len());
        for &id in tabs {
            ensure!(positions.insert(id, batch.len()).is_none(), "Repeated tab.");
            let mut item = Self::from_model(model, id).context("This tab is missing.")?;
            item.group = Some(group);
            batch.push(item);
        }
        for grid in model.grids.values() {
            let mut first = None;
            let mut complete = true;
            grid.tree.visit(&mut |id| {
                if let Some(&index) = positions.get(&id) {
                    first.get_or_insert(index);
                } else {
                    complete = false;
                }
            });
            if complete && let Some(index) = first {
                batch[index].split = Some(grid.tree.clone());
            }
        }
        list.splice(0..0, batch);
        Self::trim(list);
        Ok(())
    }
}

/// Remember which tabs (and addresses) this device had when it went
/// online. A local navigation during catch-up supersedes that address.
pub(super) struct ReplayView {
    initial: Arc<Model>,
    edited: BTreeMap<Id, (Id, ClosedTab)>,
}

impl ReplayView {
    pub fn new(initial: Arc<Model>) -> Self {
        Self {
            initial,
            edited: BTreeMap::new(),
        }
    }

    pub fn local(&mut self, model: &Model, pending: &[(Id, Command)]) {
        for (op, cmd) in pending {
            if let Command::Navigate { id, .. } = cmd
                && model.tab(*id).is_some_and(|tab| tab.url.revision == *op)
                && let Some(entry) = ClosedTab::from_model(model, *id)
            {
                self.edited.insert(*id, (*op, entry));
            }
        }
    }

    fn closing(&self, id: Id) -> Option<(Id, ClosedTab)> {
        self.edited.get(&id).cloned().or_else(|| {
            Some((
                self.initial.tab(id)?.url.revision,
                ClosedTab::from_model(&self.initial, id)?,
            ))
        })
    }
}

// Capture what the user actually had on this device. An offline peer may
// still be closing an older URL. Never take the peer's URL, history or forms.
#[derive(Default)]
pub(super) struct PeerChanges {
    closes: Vec<(Id, Option<Member>)>,
    navigated: BTreeSet<Id>,
}

impl PeerChanges {
    fn observe(&mut self, h: &Header, cmd: &Command) {
        match cmd {
            Command::Close { id, group } => self.closes.push((*id, Member::from_close(h, *group))),
            // A peer can win the same restore while our new tab already
            // has pending navigations based on our own reopen revision.
            Command::Navigate { id, .. } | Command::Reopen { id, .. } => {
                self.navigated.insert(*id);
            }
            _ => {}
        }
    }

    // A snapshot can cover tabs opened and closed while this device
    // was asleep. Only reconstruct undo for what was visible here. If
    // several disappeared, require their order or replay the full gap.
    pub(super) fn between(
        visible: &Model,
        incoming: &Model,
        recent: &VecDeque<Id>,
        members: &BTreeMap<Id, Member>,
        pending: &VecDeque<(Id, Command)>,
    ) -> Result<Self> {
        let missing: BTreeSet<_> = visible
            .nodes
            .keys()
            .copied()
            .filter(|id| visible.tab(*id).is_some() && incoming.closed.contains(id))
            .collect();
        let closed: Vec<_> = if missing.len() < 2 {
            missing.into_iter().collect()
        } else {
            let ordered: Vec<_> = recent
                .iter()
                .copied()
                .filter(|id| missing.contains(id))
                .collect();
            ensure!(ordered.len() == missing.len());
            ordered
        };
        let navigated = pending
            .iter()
            .filter_map(|(_, command)| match command {
                Command::Navigate { id, .. } if incoming.tab(*id).is_some() => Some(*id),
                _ => None,
            })
            .collect();
        let closes = closed
            .into_iter()
            .map(|id| (id, members.get(&id).copied()))
            .collect();
        Ok(Self { closes, navigated })
    }

    pub(super) fn save<'a>(
        self,
        records: &LocalRecords<'_>,
        visible: &Model,
        replay: Option<&ReplayView>,
        local: impl Iterator<Item = &'a (Id, Command)>,
        project: impl FnOnce() -> Arc<Model>,
    ) -> Result<()> {
        // Only a competing local navigation warrants a projection. Routine
        // changes to an online tab never populate the offline recovery list.
        let mut contested = BTreeSet::new();
        if !self.navigated.is_empty() {
            for (op, cmd) in local {
                if let Command::Navigate { id, .. } = cmd
                    && self.navigated.contains(id)
                    && visible.tab(*id).is_some_and(|tab| tab.url.revision == *op)
                {
                    contested.insert(*id);
                }
            }
        }
        let after = (!contested.is_empty()).then(project);
        let mut list: Option<Vec<ClosedTab>> = None;
        let mut seen = BTreeSet::new();
        for (id, member, displaced) in self
            .closes
            .into_iter()
            .map(|(id, member)| (id, member, false))
            .chain(contested.into_iter().map(|id| (id, None, true)))
        {
            if !seen.insert(id) {
                continue;
            }
            // Never undo a folder, a duplicate close or a tab closed here.
            let Some(current) = visible.tab(id) else {
                continue;
            };
            let (revision, mut tab) = if !displaced && let Some(replay) = replay {
                // A tab opened and closed during the outage can straddle frames.
                let Some(before) = replay.closing(id) else {
                    continue;
                };
                before
            } else {
                let Some(entry) = ClosedTab::from_model(visible, id) else {
                    continue;
                };
                (current.url.revision, entry)
            };
            if displaced {
                if after
                    .as_ref()
                    .and_then(|model| model.tab(id))
                    .is_none_or(|winner| winner.url.value == tab.url)
                {
                    continue;
                }
                tab.displaced = true;
                // Correlate a displaced local edit with a later close in
                // the same replay, even across a checkpoint boundary.
                tab.token = Some(revision);
            }
            let stack = match list.as_mut() {
                Some(stack) => stack,
                None => {
                    let mut current = records.read(CLOSED)?;
                    ClosedTab::retain_unrestored(visible, &mut current);
                    list.insert(current)
                }
            };
            if !displaced && replay.is_some() {
                stack.retain(|entry: &ClosedTab| !entry.displaced || entry.token != Some(revision));
            }
            let model = replay.map_or(visible, |start| &start.initial);
            if let Some(member) = member {
                member.save(tab, id, model, stack);
            } else if displaced {
                tab.push(stack);
            } else {
                tab.seated(model).push(stack);
            }
        }
        if let Some(stack) = list {
            ClosedTab::save_peer_undo(records, stack)?;
        }
        Ok(())
    }
}

pub(super) fn save_live(
    records: &LocalRecords<'_>,
    device: Id,
    visible: &Model,
    base: &Model,
    pending: &VecDeque<(Id, Command)>,
    commands: &[(Header, Command)],
    before_replay: Option<&ReplayView>,
) -> Result<()> {
    let mut changes = PeerChanges::default();
    for (h, cmd) in commands {
        if h.author != device {
            changes.observe(h, cmd);
        }
    }
    changes.save(records, visible, before_replay, pending.iter(), || {
        // A simultaneous edit is rare. Use the same model rules as replay,
        // including rejected or duplicate operations, before committing undo.
        let mut model = base.clone();
        let mut accepted = BTreeSet::new();
        for (h, cmd) in commands {
            let _ = model.apply(h.op, cmd);
            if h.author == device {
                accepted.insert(h.op);
            }
        }
        for (op, cmd) in pending {
            if !accepted.contains(op) {
                let _ = model.apply(*op, cmd);
            }
        }
        Arc::new(model)
    })
}

/// A locked receiver stores only ciphertext. At unlock, reconstruct the
/// projection from the last applied cursor, including any local operations
/// which were still in the outbox when the device locked.
#[derive(Default)]
pub(super) struct CatchUp {
    before: Option<Arc<Model>>,
    acknowledged: Vec<(Id, Command)>,
    changes: PeerChanges,
}

impl CatchUp {
    pub fn observe(&mut self, model: &Arc<Model>, device: Id, h: &Header, cmd: &Command) {
        self.before.get_or_insert_with(|| model.clone());
        if h.author == device {
            self.acknowledged.push((h.op, cmd.clone()));
        } else {
            self.changes.observe(h, cmd);
        }
    }

    pub fn save(
        self,
        records: &LocalRecords<'_>,
        pending: &VecDeque<(Id, Command)>,
        after: &Arc<Model>,
    ) -> Result<()> {
        if self.changes.closes.is_empty() && self.changes.navigated.is_empty() {
            return Ok(());
        }
        let Some(mut before) = self.before else {
            return Ok(());
        };
        let local = self.acknowledged.iter().chain(pending);
        for (op, cmd) in local.clone() {
            let _ = Arc::make_mut(&mut before).apply(*op, cmd);
        }
        self.changes
            .save(records, &before, None, local, || after.clone())
    }
}
/// Replaying a second copy of the same offline undo must leave the winning
/// revisions untouched. Only suppress the local conflict when the intended
/// state is already present. Automatic page titles can vary per device.
pub(super) fn already_restored(model: &Model, command: &Command) -> bool {
    match command {
        Command::Reopen {
            id,
            at,
            title,
            url,
            renamed,
            engine,
        } if id.get_version_num() == 5 => model.nodes.get(id).is_some_and(|node| {
            node.parent.value == at.parent
                && model.space_of(*id) == Some(at.space)
                && node.tab().is_some_and(|tab| {
                    tab.url.value == *url
                        && tab.engine.value == *engine
                        && tab.renamed == *renamed
                        && (!renamed || node.title.value == *title)
                })
        }),
        // A single pane can return to an existing (randomly named)
        // split. Both peers may propose the very same tree at the same
        // old revision. A different size, order, pane or divider is still
        // a real conflict, even if the visible URLs happen to match.
        Command::Grid {
            id,
            space,
            prior,
            tree: Some(tree),
        } if prior.is_some() || id.get_version_num() == 5 => model
            .grids
            .get(id)
            .is_some_and(|grid| grid.space == *space && grid.tree == *tree),
        _ => false,
    }
}
