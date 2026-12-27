//! Device-local undo uses the last visible address in this encrypted stream.
//! The operation sent to the relay always remains a plain close by stable ID.
use mellow_model::{Engine, Id, Model, Placement};
use serde::{Deserialize, Serialize};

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
