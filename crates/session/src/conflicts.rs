//! Recover explicit edits that lost their revision race on this device.
//! The relay history is immutable. A decision is local unless the user
//! chooses to send a new edit against the version they just reviewed.
mod layout;
mod position;

use crate::{LabError, Session, navigation::space_id};
use mellow_model::{Command, Conflict, Id, Model, Parent};
use mellow_sync::LostEdit;
use std::collections::BTreeSet;

const DECISIONS: u32 = 45;
const LIMIT: usize = 100;
type Decisions = BTreeSet<Id>;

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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Name(Id),
    SpaceName(Id),
    Position(Id),
    Layout(Id),
}

// Bound each category independently, before filtering by Space or decision.
// A burst of moves should never push a name out of the review list.
fn candidates(lost: &[LostEdit]) -> impl Iterator<Item = &LostEdit> {
    let mut seen = BTreeSet::new();
    let mut names = LIMIT;
    let mut moves = LIMIT;
    let mut layouts = LIMIT;
    lost.iter().rev().filter(move |entry| {
        let (key, remaining) = match entry.command {
            Command::Rename { id, .. } if entry.reason == Conflict::Stale => {
                (Field::Name(id), &mut names)
            }
            Command::RenameSpace { id, .. } if entry.reason == Conflict::Stale => {
                (Field::SpaceName(id), &mut names)
            }
            Command::Move { id, .. } => (Field::Position(id), &mut moves),
            Command::Grid { id, .. } => (Field::Layout(id), &mut layouts),
            _ => return false,
        };
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        // Only offer the final edit to this field, even after it is dismissed.
        seen.insert(key)
    })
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
        self.client
            .review_lost(DECISIONS, |model, lost, done: &Decisions| {
                if !model.spaces.contains_key(&space) {
                    return vec![];
                }
                candidates(lost)
                    .filter(|entry| !done.contains(&entry.op))
                    .filter_map(|entry| review(model, space, entry).map(|(choice, _)| choice))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn resolve_edit(&self, choice: EditReview, use_mine: bool) -> Result<(), LabError> {
        self.require_unlocked()?;
        let space = space_id(&choice.space)?;
        let token = choice.token.parse().map_err(|_| LabError::Changed)?;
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
                let recent = candidates(lost)
                    .map(|entry| entry.op)
                    .collect::<BTreeSet<_>>();
                done.retain(|op| recent.contains(op));
                done.insert(token);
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
