//! Recover explicit edits that lost their revision race on this device.
//! The relay history is immutable. A decision is local unless the user
//! chooses to send a new edit against the version they just reviewed.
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

// Select a stable window before filtering by Space or decision. A hidden
// item must not reappear when a newer one is resolved or a tab moves.
fn candidates(lost: &[LostEdit]) -> impl Iterator<Item = &LostEdit> {
    let mut seen = BTreeSet::new();
    lost.iter()
        .rev()
        .filter(|entry| entry.reason == Conflict::Stale)
        .filter_map(|entry| match entry.command {
            Command::Rename { id, .. } => Some(((false, id), entry)),
            Command::RenameSpace { id, .. } => Some(((true, id), entry)),
            _ => None,
        })
        .take(LIMIT)
        // Keep only the last name typed for each item. Filter before
        // applying decisions so resolving it cannot reveal earlier drafts.
        .filter_map(move |(key, entry)| seen.insert(key).then_some(entry))
}

fn review(model: &Model, space: Id, entry: &LostEdit) -> Option<(EditReview, Command)> {
    let (kind, current, mine, revision, command) = match &entry.command {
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
    /// Only this stream's own losing commands are eligible. Page titles,
    /// addresses, passwords and other devices' edits never enter the list.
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
                Ok(use_mine.then_some(command))
            })
            .map_err(|error| error.downcast().unwrap_or(LabError::Save))
    }
}
#[cfg(test)]
mod tests;
