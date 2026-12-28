//! Passwordless isolation is a separate browsing partition within the vault.
//! A directory listing never creates a local database, fetches a page or
//! opens a protected Space. Read the name only from an already open replica.
use super::{Access, IsolatedEntry, LabError, Session};
use mellow_model::{HOME, Id, ProtectedSpace};
use std::sync::Arc;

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

    pub fn isolated_spaces(&self) -> Vec<IsolatedEntry> {
        let Ok(dir) = self.directory() else {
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
                IsolatedEntry {
                    id: entry.id.to_string(),
                    label: name.unwrap_or_else(|| format!("Isolated Space {}", index + 1)),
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
