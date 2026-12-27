//! Password grants are local to one shell. A locked child retains its own
//! encrypted journal and network cursor but has no unwrapped key or model.
mod idle;
#[cfg(test)]
mod tests;
use crate::{
    Binding, Client, Files, Key, LabError, Profile, Session, Stream, private_directory,
    read_profile,
};
use idle::Grant;
use mellow_model::{Command, Id, ProtectedSpace};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use zeroize::Zeroizing;

#[derive(Clone, Debug, uniffi::Record)]
pub struct ProtectedEntry {
    pub id: String,
    pub label: String,
}

pub(crate) enum Access {
    Ordinary(Mutex<Directory>),
    Protected(Mutex<Option<Grant>>),
}

#[derive(Default)]
pub(crate) struct Directory {
    children: BTreeMap<Id, Arc<Session>>,
    pending: Option<Id>,
}

impl Directory {
    fn close(&mut self) -> Result<(), LabError> {
        self.pending = None;
        let mut result = Ok(());
        for child in self.children.values() {
            if let Err(e) = child.lock() {
                result = Err(e);
            }
        }
        result
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// A protected receiver uses the parent's membership, never its vault key.
pub(super) fn credential(profile: &Profile) -> Profile {
    Profile {
        binding: profile.binding,
        token: profile.token.clone(),
        endpoint: profile.endpoint.clone(),
        key: String::new(),
    }
}

impl Session {
    fn directory(&self) -> Result<MutexGuard<'_, Directory>, LabError> {
        let Access::Ordinary(mutex) = &self.access else {
            return Err(LabError::Locked);
        };
        mutex.lock().map_err(|_| LabError::Save)
    }

    pub(super) fn set_children_online(&self, online: bool) {
        if let Ok(dir) = self.directory() {
            for child in dir.children.values() {
                child.client.set_online(online);
            }
        }
    }

    fn check_attempt(&self, ticket: &str) -> Result<Id, LabError> {
        let id = ticket.parse().map_err(|_| LabError::Locked)?;
        if self.directory()?.pending != Some(id) || self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        Ok(id)
    }

    fn child_files(&self, entry: &ProtectedSpace) -> Files {
        let parent = self.files.binding;
        let stream = Stream {
            server: parent.stream.server,
            scope: entry.id,
            epoch: entry.epoch,
        };
        let directory = self
            .files
            .directory
            .join("spaces")
            .join(parent.stream.scope.to_string())
            .join(stream.scope.to_string());
        Files {
            // There is no child credentials file, including for a local-only Space.
            source: PathBuf::new(),
            directory,
            binding: Binding {
                stream,
                device: parent.device,
            },
        }
    }

    fn make_child(
        &self,
        files: Files,
        profile: Profile,
        key: Option<Key>,
    ) -> anyhow::Result<Session> {
        anyhow::ensure!(
            profile.binding == self.files.binding,
            "The device profile changed."
        );
        let stream = files.binding.stream;
        if key.is_some() {
            private_directory(&files.directory)?;
        }
        let mut child =
            Self::with_client(files, self.paired, self._runtime.clone(), |db| match key {
                Some(key) if db.try_exists()? => {
                    let child = Client::resume_locked_space(db, profile, stream, false)?;
                    child.unlock(key)?;
                    Ok(child)
                }
                Some(key) => Client::start_space(db, profile, stream, key, false),
                None => {
                    Client::resume_locked_space(db, profile, stream, self.client.network_enabled())
                }
            })?;
        child.access = Access::Protected(Mutex::new(None));
        Ok(child)
    }

    /// A remote directory entry alone never opts a new device into a stream.
    /// Errors in one journal must not prevent use of the ordinary browser.
    pub(super) fn resume_locked_children(&self, account: &Profile) {
        let snapshot = self.client.snapshot();
        let (Some(model), Ok(mut dir)) = (snapshot.model.as_ref(), self.directory()) else {
            return;
        };
        for entry in &model.protected {
            let files = self.child_files(entry);
            if files.database().is_file()
                && let Ok(child) = self.make_child(files, credential(account), None)
            {
                dir.children.insert(entry.id, Arc::new(child));
            }
        }
    }

    /// Recheck the request after the expensive password work. A prompt
    /// dismissed during derivation must not unlock an unobserved background tab.
    fn admit(
        &self,
        attempt: Id,
        entry: ProtectedSpace,
        key: Key,
        new: bool,
    ) -> Result<Arc<Self>, LabError> {
        let mut dir = self.directory()?;
        if dir.pending != Some(attempt) {
            return Err(LabError::Locked);
        }
        dir.pending = None;
        let snapshot = self.client.snapshot();
        let model = snapshot.model.as_ref().ok_or(LabError::Locked)?;
        if !new && !model.protected.contains(&entry) {
            return Err(LabError::Space);
        }
        let id = entry.id;
        let child = if let Some(parked) = dir.children.get(&id) {
            // A lease must never revive a callback owned by the previous UI.
            if new || Arc::strong_count(parked) != 1 || parked.client.snapshot().model.is_some() {
                return Err(LabError::SpaceBusy);
            }
            parked
                .client
                .unlock(key)
                .map_err(|_| LabError::SpacePassword)?;
            Arc::clone(parked)
        } else {
            let profile = read_profile(&self.files.source).map_err(|_| LabError::Profile)?;
            let child = Arc::new(
                self.make_child(self.child_files(&entry), profile, Some(key))
                    .map_err(|_| LabError::Save)?,
            );
            if new {
                // Commit the local child while it is offline. Publish its
                // reference before allowing the first encrypted page upload.
                child.rename_space(String::new(), "Protected Space".into())?;
                self.client
                    .edit(Command::Protect(entry))
                    .map_err(|_| LabError::Save)?;
            }
            dir.children.insert(id, child.clone());
            child
        };
        if let Err(e) = Self::arm(&child) {
            child.lock()?;
            return Err(e);
        }
        child
            .client
            .set_online(self.paired && self.client.network_enabled());
        Ok(child)
    }
}

#[uniffi::export]
impl Session {
    pub fn is_protected(&self) -> bool {
        matches!(self.access, Access::Protected(_))
    }

    pub fn protected_spaces(&self) -> Vec<ProtectedEntry> {
        if self.is_protected() {
            return vec![];
        }
        let snapshot = self.client.snapshot();
        let Some(model) = snapshot.model.as_ref() else {
            return vec![];
        };
        model
            .protected
            .iter()
            .enumerate()
            .map(|(index, entry)| ProtectedEntry {
                id: entry.id.to_string(),
                label: format!("Protected Space {}", index + 1),
            })
            .collect()
    }

    /// Call on the foreground thread before dispatching the password work.
    pub fn begin_protected(&self) -> Result<String, LabError> {
        let mut dir = self.directory()?;
        if self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let id = Id::new_v4();
        dir.pending = Some(id);
        Ok(id.to_string())
    }

    pub fn lock_protected_spaces(&self) -> Result<(), LabError> {
        if let Access::Protected(grant) = &self.access {
            *grant.lock().map_err(|_| LabError::Save)? = None;
            self.client.lock().map_err(|_| LabError::Save)
        } else {
            self.directory()?.close()
        }
    }

    pub fn create_protected(
        &self,
        ticket: String,
        password: String,
    ) -> Result<Arc<Session>, LabError> {
        let password = Zeroizing::new(password);
        let id = self.check_attempt(&ticket)?;
        if !Key::valid_space_password(&password) {
            return Err(LabError::PasswordLength);
        }
        let (entry, key) =
            Key::protect_space(self.files.binding.stream, &password).map_err(|_| LabError::Save)?;
        self.admit(id, entry, key, true)
    }

    pub fn open_protected(
        &self,
        ticket: String,
        space: String,
        password: String,
    ) -> Result<Arc<Session>, LabError> {
        let password = Zeroizing::new(password);
        let attempt = self.check_attempt(&ticket)?;
        let id: Id = space.parse().map_err(|_| LabError::Space)?;
        let entry = self
            .client
            .snapshot()
            .model
            .as_ref()
            .and_then(|model| model.protected.iter().find(|e| e.id == id))
            .cloned()
            .ok_or(LabError::Space)?;
        let key = Key::open_space(self.files.binding.stream, &entry, &password)
            .map_err(|_| LabError::SpacePassword)?;
        self.admit(attempt, entry, key, false)
    }

    /// Only actual local input events in this Space may renew the grant.
    pub fn protected_input(&self) -> bool {
        self.check_grant(true, None)
    }

    pub fn protected_active(&self) -> bool {
        self.check_grant(false, None)
    }
}
