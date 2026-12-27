//! Device-local undo uses the last visible address in this encrypted stream.
//! The operation sent to the relay always remains a plain close by stable ID.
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
pub(super) fn save_closes(
    records: &LocalRecords<'_>,
    visible: &Model,
    ids: impl IntoIterator<Item = Id>,
) -> Result<()> {
    let mut list = None;
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        let Some(tab) = ClosedTab::from_model(visible, id) else {
            // Folders, tabs already closed locally and tabs created and
            // removed within an unseen batch never enter this stack.
            continue;
        };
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

pub(super) fn peer_close(device: Id, h: &Header, cmd: &Command) -> Option<Id> {
    match cmd {
        Command::Close { id } if h.author != device => Some(*id),
        _ => None,
    }
}

/// A locked receiver stores only ciphertext. At unlock, reconstruct the
/// projection from the last applied cursor, including any local operations
/// which were still in the outbox when the device locked.
#[derive(Default)]
pub(super) struct CatchUp {
    before: Option<Arc<Model>>,
    acknowledged: Vec<(Id, Command)>,
    closes: Vec<Id>,
}

impl CatchUp {
    pub fn observe(&mut self, model: &Arc<Model>, device: Id, h: &Header, cmd: &Command) {
        self.before.get_or_insert_with(|| model.clone());
        if h.author == device {
            self.acknowledged.push((h.op, cmd.clone()));
        } else if let Some(id) = peer_close(device, h, cmd) {
            self.closes.push(id);
        }
    }

    pub fn save(self, records: &LocalRecords<'_>, pending: &VecDeque<(Id, Command)>) -> Result<()> {
        if self.closes.is_empty() {
            return Ok(());
        }
        let Some(mut before) = self.before else {
            return Ok(());
        };
        for (op, cmd) in self.acknowledged.iter().chain(pending) {
            let _ = Arc::make_mut(&mut before).apply(*op, cmd);
        }
        save_closes(records, &before, self.closes)
    }
}
