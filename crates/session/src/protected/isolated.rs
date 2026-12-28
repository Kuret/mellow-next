//! Passwordless isolation is a separate browsing partition within the vault.
//! A directory listing never creates a local database, fetches a page or
//! opens a protected Space. Read the name only from an already open replica.
use super::{Access, IsolatedEntry, LabError, Session};
use mellow_model::{HOME, Id, ProtectedSpace};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum SpaceKind {
    Ordinary,
    Isolated,
    Protected,
}

#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct SpaceChoice {
    pub id: String,
    pub label: String,
    pub kind: SpaceKind,
}

#[uniffi::export]
impl Session {
    /// Local shell identity of either kind of isolated Space. This opaque
    /// value alone conveys no access to the Space behind it.
    pub fn partition_id(&self) -> Option<String> {
        self.is_isolated()
            .then(|| self.files.binding.stream.scope.to_string())
    }

    /// Passwordless destinations only, for operations that cannot prompt.
    pub fn isolated_id(&self) -> Option<String> {
        matches!(self.access, Access::Isolated).then(|| self.files.binding.stream.scope.to_string())
    }

    /// A window supplies only the partitions it actually entered. Merely
    /// syncing an isolated stream or reviewing a destination cannot open it.
    /// Keep the opaque directory label for protected Spaces outside the view.
    pub fn open_spaces(&self, partitions: Vec<String>) -> Vec<SpaceChoice> {
        let Ok(mut dir) = self.directory() else {
            return vec![];
        };
        let snapshot = self.client.snapshot();
        let Some(model) = snapshot.model.as_ref() else {
            return vec![];
        };
        let mut choices: Vec<_> = std::iter::once(&HOME)
            .chain(&model.space_order)
            .map(|id| SpaceChoice {
                id: id.to_string(),
                label: model.spaces[id].name.value.clone(),
                kind: SpaceKind::Ordinary,
            })
            .collect();
        if partitions.is_empty() {
            return choices;
        }
        let visible: std::collections::BTreeSet<Id> = partitions
            .into_iter()
            .filter_map(|s| s.parse().ok())
            .collect();
        let (mut isolated, mut protected) = (0, 0);
        for entry in &model.protected {
            let kind = match entry.format {
                ProtectedSpace::PASSWORD => {
                    protected += 1;
                    SpaceKind::Protected
                }
                ProtectedSpace::VAULT => {
                    isolated += 1;
                    SpaceKind::Isolated
                }
                _ => continue,
            };
            let Some(child) = dir
                .children
                .get(&entry.id)
                .filter(|_| visible.contains(&entry.id))
            else {
                continue;
            };
            let label = match kind {
                SpaceKind::Protected if child.protected_active() => {
                    format!("Protected Space {protected}")
                }
                SpaceKind::Isolated if !child.is_protected() => {
                    let child = child.client.snapshot();
                    let Some(data) = child.model.as_ref() else {
                        continue;
                    };
                    data.spaces
                        .get(&HOME)
                        .filter(|space| !space.name.revision.is_nil())
                        .map_or_else(
                            || format!("Isolated Space {isolated}"),
                            |space| space.name.value.clone(),
                        )
                }
                _ => continue,
            };
            if kind == SpaceKind::Isolated {
                dir.isolated_labels.insert(entry.id, label.clone());
            }
            choices.push(SpaceChoice {
                id: entry.id.to_string(),
                label,
                kind,
            });
        }
        choices
    }

    pub fn isolated_spaces(&self) -> Vec<IsolatedEntry> {
        let Ok(mut dir) = self.directory() else {
            return vec![];
        };
        let snapshot = self.client.snapshot();
        let Some(model) = snapshot.model.as_ref() else {
            return vec![];
        };
        model
            .protected
            .iter()
            .filter(|e| e.format == ProtectedSpace::VAULT)
            .enumerate()
            .map(|(index, entry)| {
                let name = dir
                    .children
                    .get(&entry.id)
                    .filter(|child| matches!(child.access, Access::Isolated))
                    .and_then(|child| child.client.snapshot().model.clone())
                    .and_then(|m| {
                        m.spaces
                            .get(&HOME)
                            .filter(|space| !space.name.revision.is_nil())
                            .map(|space| space.name.value.clone())
                    });
                if let Some(name) = name {
                    dir.isolated_labels.insert(entry.id, name);
                }
                IsolatedEntry {
                    id: entry.id.to_string(),
                    label: dir
                        .isolated_labels
                        .get(&entry.id)
                        .cloned()
                        .unwrap_or_else(|| format!("Isolated Space {}", index + 1)),
                }
            })
            .collect()
    }

    pub fn create_isolated(&self, title: String) -> Result<Arc<Self>, LabError> {
        let name = crate::organize::name(&title)?;
        let attempt = self.begin_child()?;
        let (entry, key) = self
            .client
            .isolated_space_key(None)
            .map_err(|_| LabError::Save)?;
        self.admit(attempt, entry, key, Some(name))
    }

    pub fn open_isolated(&self, space: String) -> Result<Arc<Self>, LabError> {
        let id: Id = space.parse().map_err(|_| LabError::Space)?;
        let attempt = self.begin_child()?;
        let (entry, key) = self
            .client
            .isolated_space_key(Some(id))
            .map_err(|_| LabError::Space)?;
        self.admit(attempt, entry, key, None)
    }
}
