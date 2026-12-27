//! Device-local undo uses the last visible address in this encrypted stream.
//! Only this device keeps the undo stack and the addresses it lost during replay.
use crate::records::LocalRecords;
use anyhow::Result;
use mellow_model::{Command, Engine, Id, Model, Placement};
use mellow_wire::Header;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
};

pub const CLOSED: u32 = 3;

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
}

impl ClosedTab {
    pub fn from_model(model: &Model, id: Id) -> Option<Self> {
        let tab = model.tab(id)?;
        let parent = model.nodes.get(&id)?.parent.value;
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
            token: Some(Id::new_v4()),
            displaced: false,
            renamed: tab.renamed,
            title: model.label(id).unwrap_or_default().to_owned(),
            url: tab.url.value.clone(),
        })
    }

    pub fn push(self, list: &mut Vec<Self>) {
        list.insert(0, self);
        list.truncate(30);
    }
}

// Capture what the user actually had on this device. An offline peer may
// still be closing an older URL. Never take the peer's URL, history or forms.
#[derive(Default)]
struct PeerChanges {
    closes: Vec<Id>,
    navigated: BTreeSet<Id>,
}

impl PeerChanges {
    fn observe(&mut self, cmd: &Command) {
        match cmd {
            Command::Close { id } => self.closes.push(*id),
            Command::Navigate { id, .. } => {
                self.navigated.insert(*id);
            }
            _ => {}
        }
    }

    fn save<'a>(
        self,
        records: &LocalRecords<'_>,
        visible: &Model,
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
        let mut list = None;
        let mut seen = BTreeSet::new();
        for (id, displaced) in self
            .closes
            .into_iter()
            .map(|id| (id, false))
            .chain(contested.into_iter().map(|id| (id, true)))
        {
            if !seen.insert(id) {
                continue;
            }
            let Some(mut tab) = ClosedTab::from_model(visible, id) else {
                // Folders, tabs already closed locally and tabs created and
                // removed within an unseen batch never enter this stack.
                continue;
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
            }
            let stack = match list.as_mut() {
                Some(stack) => stack,
                None => list.insert(records.read(CLOSED)?),
            };
            tab.push(stack);
        }
        if let Some(stack) = list {
            records.write(CLOSED, &stack)?;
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
) -> Result<()> {
    let mut changes = PeerChanges::default();
    for (h, cmd) in commands {
        if h.author != device {
            changes.observe(cmd);
        }
    }
    changes.save(records, visible, pending.iter(), || {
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
            self.changes.observe(cmd);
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
        self.changes.save(records, &before, local, || after.clone())
    }
}
