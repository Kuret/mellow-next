//! Child Spaces own their encrypted journal, credentials boundary and network
//! cursor. A password grant is local to one shell. Losing that grant removes
//! the model and key without interrupting other browsing partitions.
mod idle;
mod isolated;
mod transfer;
pub use isolated::{SpaceChoice, SpaceKind};
pub use transfer::AddressMove;
#[cfg(test)]
pub(crate) mod tests;
use crate::{Binding, Client, Files, Key, LabError, Profile, Session, Stream, private_directory};
use idle::Grant;
use mellow_model::{Command, HOME, Id, ProtectedSpace};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use zeroize::Zeroizing;

#[derive(Clone, Debug, uniffi::Record)]
pub struct ProtectedEntry {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct IsolatedEntry {
    pub id: String,
    pub label: String,
}

pub(crate) enum Access {
    Ordinary(Arc<Mutex<Directory>>),
    Isolated,
    Protected(Mutex<Option<Grant>>),
}

#[derive(Default)]
pub(crate) struct Directory {
    children: BTreeMap<Id, Arc<Session>>,
    // The launcher can identify a visited passwordless Space after locking
    // it. Never retain protected titles or outlive the main vault.
    isolated_labels: BTreeMap<Id, String>,
    pending: Option<Id>,
    /// The list store, shared with the child Spaces.
    pub(crate) lists: Option<Arc<crate::filters::Lists>>,
}

impl Directory {
    fn close(&mut self, all: bool) -> Result<(), LabError> {
        self.pending = None;
        if all {
            self.isolated_labels.clear();
        }
        let mut result = Ok(());
        for child in self.children.values() {
            if !all && !child.is_protected() {
                continue;
            }
            if let Err(e) = child.lock() {
                result = Err(e);
            }
        }
        result
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = self.close(true);
    }
}

impl Session {
    fn directory(&self) -> Result<MutexGuard<'_, Directory>, LabError> {
        let Access::Ordinary(mutex) = &self.access else {
            return Err(LabError::Locked);
        };
        mutex.lock().map_err(|_| LabError::Save)
    }

    pub(super) fn for_each_stream(&self, signal: impl Fn(&Client)) {
        if !self.paired {
            return;
        }
        signal(&self.client);
        if let Ok(dir) = self.directory() {
            for child in dir.children.values() {
                signal(&child.client);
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
            storage: Default::default(),
            site_root: cfg!(windows).then(|| self.files.directory.clone()),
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
        entry: &ProtectedSpace,
    ) -> anyhow::Result<Session> {
        anyhow::ensure!(
            profile.binding == self.files.binding,
            "The device profile changed."
        );
        let stream = files.binding.stream;
        if key.is_some() {
            private_directory(&files.directory)?;
        }
        let fresh = key.is_some() && !files.database().try_exists()?;
        let mut child =
            Self::with_client(files, self.paired, self._runtime.clone(), |db| match key {
                Some(key) if db.try_exists()? => {
                    let child = Client::resume_locked_space(db, profile, stream, false)?;
                    child.unlock(key)?;
                    Ok(child)
                }
                Some(key) => Client::start_space(db, profile, stream, key, false),
                None => Client::resume_locked_space(db, profile, stream, false),
            })?;
        child.client.inherit_delivery(&self.client)?;
        let Access::Ordinary(directory) = &self.access else {
            anyhow::bail!(LabError::Locked);
        };
        child.vault = Some(Arc::downgrade(&self.client));
        child.password_device = self.password_device.clone();
        child.siblings = Arc::downgrade(directory);
        // A child has no credentials file. Its first-use policy comes from
        // the owner while its site store stays completely independent.
        child.fresh_on_device =
            fresh && matches!(self.files.storage, crate::storage::Storage::Device(_));
        child.access = match entry.format {
            ProtectedSpace::PASSWORD => Access::Protected(Mutex::new(None)),
            ProtectedSpace::VAULT => Access::Isolated,
            _ => anyhow::bail!("Unknown Space format."),
        };
        if fresh {
            // Inherit this device's presentation and history policy once.
            // Selection, history and the actual page records stay separate.
            let p = self.preferences();
            child.write_preferences(crate::Preferences {
                appearance: p.appearance,
                search: p.search,
                right_side: p.right_side,
                sidebar_width: p.sidebar_width,
                compact: p.compact,
                remember_history: p.remember_history,
                wallpaper: p.wallpaper,
                ..Default::default()
            })?;
        }
        child.watch_password_hints();
        Ok(child)
    }

    /// A remote directory entry alone never opts a new device into a stream.
    /// Errors in one journal must not prevent use of the ordinary browser.
    pub(super) fn resume_children(&self, account: &Profile) {
        let snapshot = self.client.snapshot();
        let (Some(model), Ok(mut dir)) = (snapshot.model.as_ref(), self.directory()) else {
            return;
        };
        for entry in &model.protected {
            let files = self.child_files(entry);
            if !files.database().is_file() {
                continue;
            }
            // Passwords remain unavailable after restart. An already visited
            // isolated partition can use the current unlocked vault.
            let key = match entry.format {
                ProtectedSpace::PASSWORD if self.paired => None,
                ProtectedSpace::VAULT => {
                    let Ok((_, key)) = self.client.isolated_space_key(Some(entry.id)) else {
                        continue;
                    };
                    Some(key)
                }
                _ => continue,
            };
            if let Ok(child) = self.make_child(files, account.credential(), key, entry) {
                child
                    .client
                    .set_online(self.paired && self.client.network_enabled());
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
        name: Option<String>,
    ) -> Result<Arc<Self>, LabError> {
        let mut dir = self.directory()?;
        if dir.pending != Some(attempt) {
            return Err(LabError::Locked);
        }
        dir.pending = None;
        let snapshot = self.client.snapshot();
        let model = snapshot.model.as_ref().ok_or(LabError::Locked)?;
        if name.is_none() && !model.protected.contains(&entry) {
            return Err(LabError::Space);
        }
        let id = entry.id;
        let child = if let Some(parked) = dir.children.get(&id) {
            // A lease must never revive a callback owned by the previous UI.
            if name.is_some() || Arc::strong_count(parked) != 1 {
                return Err(LabError::SpaceBusy);
            }
            if parked.is_protected() != (entry.format == ProtectedSpace::PASSWORD) {
                return Err(LabError::Space);
            }
            if parked.client.snapshot().model.is_none() {
                parked.client.unlock(key).map_err(|error| {
                    if error.is::<mellow_sync::NeedsUpdate>() {
                        LabError::NeedsUpdate
                    } else if parked.is_protected() {
                        LabError::SpacePassword
                    } else {
                        LabError::Save
                    }
                })?;
            } else if parked.is_protected() {
                return Err(LabError::SpaceBusy);
            }
            Arc::clone(parked)
        } else {
            let profile = self.device_profile().map_err(|_| LabError::Profile)?;
            let child = Arc::new(
                self.make_child(
                    self.child_files(&entry),
                    profile.credential(),
                    Some(key),
                    &entry,
                )
                .map_err(|error| match crate::profile::opening(error) {
                    LabError::NeedsUpdate => LabError::NeedsUpdate,
                    _ => LabError::Save,
                })?,
            );
            if let Some(name) = name {
                // Commit the local child while it is offline. Publish its
                // reference before allowing the first encrypted page upload.
                child
                    .client
                    .edit(Command::RenameSpace {
                        id: HOME,
                        prior: HOME,
                        name,
                    })
                    .map_err(|_| LabError::Save)?;
                self.client
                    .edit(Command::Protect(entry))
                    .map_err(|_| LabError::Save)?;
            }
            dir.children.insert(id, child.clone());
            child
        };
        if child.is_protected()
            && let Err(e) = Self::arm(&child)
        {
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

    /// Password-protected Spaces also require an isolated engine partition.
    pub fn is_isolated(&self) -> bool {
        !matches!(self.access, Access::Ordinary(_))
    }

    pub fn protected_spaces(&self) -> Vec<ProtectedEntry> {
        if self.is_isolated() {
            return vec![];
        }
        let snapshot = self.client.snapshot();
        let Some(model) = snapshot.model.as_ref() else {
            return vec![];
        };
        model
            .protected
            .iter()
            .filter(|entry| entry.format == ProtectedSpace::PASSWORD)
            .enumerate()
            .map(|(index, entry)| ProtectedEntry {
                id: entry.id.to_string(),
                label: format!("Protected Space {}", index + 1),
            })
            .collect()
    }

    /// Call on the foreground thread before dispatching the password work.
    pub fn begin_protected(&self) -> Result<String, LabError> {
        Ok(self.begin_child()?.to_string())
    }

    /// Dismiss a single prompt without disturbing another open Space or a
    /// newer request. A completed handoff must be closed by its own owner.
    pub fn cancel_protected(&self, ticket: String) -> Result<(), LabError> {
        let id = ticket.parse().map_err(|_| LabError::Locked)?;
        let mut dir = self.directory()?;
        if dir.pending == Some(id) {
            dir.pending = None;
        }
        Ok(())
    }

    pub fn lock_protected_spaces(&self) -> Result<(), LabError> {
        self.revoke_access(false)
    }
}

impl Session {
    fn begin_child(&self) -> Result<Id, LabError> {
        let mut dir = self.directory()?;
        if self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let id = Id::new_v4();
        dir.pending = Some(id);
        Ok(id)
    }

    pub(super) fn revoke_access(&self, all: bool) -> Result<(), LabError> {
        match &self.access {
            Access::Protected(grant) => {
                let mut guard = grant.lock().map_err(|_| LabError::Save)?;
                *guard = None;
                self.lock_client()
            }
            Access::Ordinary(_) => self.directory()?.close(all),
            Access::Isolated => Ok(()),
        }
    }
}

#[uniffi::export]
impl Session {
    pub fn create_protected(
        &self,
        ticket: String,
        password: String,
    ) -> Result<Arc<Session>, LabError> {
        self.create_named_protected(ticket, String::new(), password)
    }

    /// The name is written only to the independently encrypted child stream.
    /// The directory continues to use its numbered label while locked.
    pub fn create_named_protected(
        &self,
        ticket: String,
        title: String,
        password: String,
    ) -> Result<Arc<Session>, LabError> {
        let password = Zeroizing::new(password);
        let id = self.check_attempt(&ticket)?;
        let name = self.protected_title(title)?;
        if !Key::valid_space_password(&password) {
            return Err(LabError::PasswordLength);
        }
        let (entry, key) =
            Key::protect_space(self.files.binding.stream, &password).map_err(|_| LabError::Save)?;
        self.admit(id, entry, key, Some(name))
    }

    pub fn protected_title(&self, title: String) -> Result<String, LabError> {
        if title.trim().is_empty() {
            Ok("Protected Space".into())
        } else {
            crate::organize::name(&title)
        }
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
            .and_then(|model| {
                model
                    .protected
                    .iter()
                    .find(|e| e.id == id && e.format == ProtectedSpace::PASSWORD)
            })
            .cloned()
            .ok_or(LabError::Space)?;
        let key = Key::open_space(self.files.binding.stream, &entry, &password)
            .map_err(|_| LabError::SpacePassword)?;
        self.admit(attempt, entry, key, None)
    }

    /// Local input in this Space also counts while its sidebar is empty.
    pub fn protected_input(&self) -> bool {
        self.check_grant(true, None)
    }

    /// Only the foreground shell can attest that a page is on screen. Do not
    /// derive this from the selected tab ID, remote edits or renderer events.
    pub fn protected_display(&self, showing_page: bool) -> bool {
        self.check_grant(showing_page, None)
    }

    pub fn protected_active(&self) -> bool {
        self.check_grant(false, None)
    }
}
