//! Recover explicit edits that lost their revision race on this device.
//! The relay history is immutable. A decision is local unless the user
//! chooses to send a new edit against the version they just reviewed.
mod layout;
mod position;

use crate::{LabError, Session, filters, navigation::space_id};
use mellow_model::{Command, Id, Model, Parent};
use mellow_sync::{
    LostEdit,
    recovery::reviews::{DECISIONS, Decisions, candidates},
};

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct EditReview {
    pub token: String,
    pub space: String,
    pub revision: String,
    pub kind: String,
    pub current: String,
    pub mine: String,
    /// Some conflicts are informational. Only the current state can be kept.
    pub blocked: Option<String>,
}

fn review(model: &Model, space: Id, entry: &LostEdit) -> Option<(EditReview, Command)> {
    let (kind, current, mine, revision, command) = match &entry.command {
        Command::Move { id, at, .. } => return position::review(model, space, entry.op, *id, *at),
        Command::Grid { .. } => return layout::review(model, space, entry),
        Command::Rename { id, title, .. } => {
            let item = model.nodes.get(id)?;
            if item.parent.value != Parent::Essentials && model.space_of(*id) != Some(space) {
                return None;
            }
            let revision = item.title.revision;
            (
                if item.tab().is_some() {
                    "Tab name"
                } else {
                    "Folder name"
                },
                item.label(),
                title,
                revision,
                Command::Rename {
                    id: *id,
                    prior: revision,
                    title: title.clone(),
                },
            )
        }
        Command::RenameSpace { id, name, .. } if *id == space => {
            let current = &model.spaces.get(id)?.name;
            (
                "Space name",
                current.value.as_str(),
                name,
                current.revision,
                Command::RenameSpace {
                    id: *id,
                    prior: current.revision,
                    name: name.clone(),
                },
            )
        }
        _ => return None,
    };
    (current != mine).then(|| {
        (
            EditReview {
                token: entry.op.to_string(),
                space: space.to_string(),
                revision: revision.to_string(),
                kind: kind.into(),
                current: current.into(),
                mine: mine.clone(),
                blocked: None,
            },
            command,
        )
    })
}

#[uniffi::export]
impl Session {
    /// Only explicit losing commands from this device and stream are eligible.
    /// Page title updates and navigation events are handled independently.
    pub fn edit_reviews(&self, space: String) -> Vec<EditReview> {
        let Ok(space) = space_id(&space) else {
            return vec![];
        };
        let snapshot = self.visible_snapshot();
        if snapshot.model.is_none() || snapshot.conflicts == 0 {
            return vec![];
        }
        let mut choices = self
            .client
            .review_lost(DECISIONS, |model, lost, done: &Decisions| {
                if !model.spaces.contains_key(&space) {
                    return vec![];
                }
                candidates(lost)
                    .filter(|entry| !done.contains(&entry.op))
                    .filter_map(|entry| review(model, space, entry).map(|(choice, _)| choice))
                    .collect()
            })
            .unwrap_or_default();
        choices.extend(filters::reviews(self, space));
        choices
    }

    pub fn resolve_edit(&self, choice: EditReview, use_mine: bool) -> Result<(), LabError> {
        self.require_unlocked()?;
        let space = space_id(&choice.space)?;
        let token = choice.token.parse().map_err(|_| LabError::Changed)?;
        if let Some(result) = filters::resolve(self, space, &choice, use_mine) {
            return result;
        }
        self.client
            .resolve_lost(DECISIONS, |model, lost, done: &mut Decisions| {
                if done.contains(&token) || !model.spaces.contains_key(&space) {
                    return Err(LabError::Changed.into());
                }
                let (current, command) = candidates(lost)
                    .find(|entry| entry.op == token)
                    .and_then(|entry| review(model, space, entry))
                    .ok_or(LabError::Changed)?;
                // Never trust a stale dialog or use text returned by a shell as
                // the content of a command. Rebuild it from the encrypted log.
                if current != choice || (use_mine && current.blocked.is_some()) {
                    return Err(LabError::Changed.into());
                }
                done.record(lost, token);
                if !use_mine {
                    return Ok(None);
                }
                // Restoring a split that has already been dissolved creates
                // a fresh grid. The deleted grid ID must never return.
                let mut command = command;
                if let Command::Grid {
                    id, prior: None, ..
                } = &mut command
                {
                    *id = Id::new_v4();
                }
                Ok(Some(command))
            })
            .map_err(|error| error.downcast().unwrap_or(LabError::Save))
    }
}
#[cfg(test)]
mod tests;
