//! Only selectors live in the ordinary directory. A separate Space resolves
//! the IDs in its own policy against that directory while both are unlocked.
mod cache;
mod hints;
mod mobile;
use cache::Choice;
pub use cache::PasswordCache;
pub use mobile::*;
#[cfg(test)]
mod tests;

use crate::{Client, LabError, Session, filters::site::Page};
pub use mellow_model::PasswordAccess;
use mellow_model::{Command, Conflict, HOME, Id, Model, PasswordEdit, PasswordSelector};
use mellow_sync::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const LOCAL: u32 = 50;

#[derive(Default)]
pub(super) struct Device {
    generation: AtomicU64,
    writes: std::sync::Mutex<()>,
    unlocked: std::sync::RwLock<Option<Unlocked>>,
    hints: std::path::PathBuf,
    has_hints: AtomicBool,
    unswept: AtomicBool,
}

struct Unlocked {
    hint_key: crate::Key,
    local: Local,
    cache: Choice,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Local {
    confirmed: BTreeMap<Id, Id>,
    suggest_saves: bool,
    #[serde(default)]
    offers_disabled: bool,
}

#[derive(Clone, Eq, PartialEq)]
pub struct PasswordAccount {
    pub id: Id,
    pub name: Option<String>,
    pub revision: Id,
    pub confirmed: bool,
}

#[derive(Clone, Eq, PartialEq)]
pub struct PasswordSettings {
    /// For the policy editor. Dispatch requires both membership in allowed
    /// and a confirmed binding on this device.
    pub accounts: Vec<PasswordAccount>,
    pub allowed: Vec<Id>,
    pub access: PasswordAccess,
    pub revision: Id,
    pub exclusions: Vec<String>,
    pub suggest_saves: bool,
    /// What this device may keep between lookups. Never synced.
    pub cache: PasswordCache,
    epoch: Id,
    // Invalidates an outstanding comparison even across lock + unlock.
    generation: u64,
    partition: Id,
    space: Id,
    exclusions_at: Vec<Id>,
}

pub fn password_site(url: &str) -> Option<String> {
    let page = Page::parse(url)?;
    page.storable(false).then(|| page.key(false))
}

fn available(client: &Client) -> Result<Arc<Model>, LabError> {
    let view = client.snapshot();
    let model = view.model.clone().ok_or(LabError::Locked)?;
    if view.replaying || view.held.is_some() || matches!(view.connection, Connection::Paused(_)) {
        return Err(LabError::DeviceAccess);
    }
    Ok(model)
}

fn save_error(error: anyhow::Error) -> LabError {
    match error.downcast_ref::<Conflict>() {
        Some(Conflict::Stale | Conflict::Missing) => LabError::Changed,
        _ => error.downcast::<LabError>().unwrap_or(LabError::Save),
    }
}

impl Session {
    /// A cheap invalidation token for windows. Always resolve the actual
    /// settings again at the point of use.
    pub fn password_revision(&self) -> u64 {
        let mut token = DefaultHasher::new();
        let own = self.visible_snapshot();
        own.changed_at.hash(&mut token);
        own.model.is_some().hash(&mut token);
        if let Some(directory) = self.vault.as_ref().and_then(|v| v.upgrade()) {
            directory.snapshot().changed_at.hash(&mut token);
        }
        if let Some(device) = &self.password_device {
            device.generation.load(Ordering::Acquire).hash(&mut token);
        }
        token.finish()
    }

    pub(super) fn invalidate_passwords(&self) {
        if let Some(device) = &self.password_device {
            device.generation.fetch_add(1, Ordering::Release);
        }
    }

    pub(super) fn load_password_device(&self, key: Option<crate::Key>) {
        if let Some(device) = &self.password_device {
            let writer = device.writes.lock().unwrap_or_else(|e| e.into_inner());
            let local = self.client.read_local::<Local>(LOCAL).ok();
            let cache = Choice::load(&self.client);
            let mut slot = device.unlocked.write().unwrap_or_else(|e| e.into_inner());
            if self.client.snapshot().model.is_some() {
                *slot = key.zip(local).map(|(hint_key, local)| Unlocked {
                    hint_key,
                    local,
                    cache,
                });
                let off = slot.is_some() && cache.mode == PasswordCache::Off;
                self.invalidate_passwords();
                drop(slot);
                // Finish an interrupted switch, or clear what an earlier
                // build saved after it. Neither can hold up an unlock.
                if off {
                    let _ = device.sweep();
                }
                drop(writer);
                self.prune_password_hints();
            }
        }
    }

    fn password_local(&self) -> Result<(Local, Choice, u64), LabError> {
        let device = self.password_device.as_ref().ok_or(LabError::Profile)?;
        let slot = device.unlocked.read().map_err(|_| LabError::Locked)?;
        let state = slot.as_ref().ok_or(LabError::Locked)?;
        let (local, cache) = (state.local.clone(), state.cache);
        Ok((local, cache, device.generation.load(Ordering::Acquire)))
    }

    fn update_password_local(&self, update: impl FnOnce(&mut Local)) -> Result<(), LabError> {
        let directory = self.password_directory()?;
        let device = self.password_device.as_ref().ok_or(LabError::Profile)?;
        let _writer = device.writes.lock().map_err(|_| LabError::Save)?;
        let mut saved = None;
        directory
            .update_local(LOCAL, |local: &mut Local| {
                update(local);
                saved = Some(local.clone());
            })
            .map_err(save_error)?;
        let mut slot = device.unlocked.write().map_err(|_| LabError::Locked)?;
        slot.as_mut().ok_or(LabError::Locked)?.local = saved.ok_or(LabError::Save)?;
        self.invalidate_passwords();
        Ok(())
    }

    fn password_directory(&self) -> Result<Arc<Client>, LabError> {
        self.require_unlocked()?;
        if self.password_device.is_none() {
            return Err(LabError::Profile);
        }
        let directory = match &self.vault {
            Some(client) => client.upgrade().ok_or(LabError::Locked)?,
            None => self.client.clone(),
        };
        available(&directory)?;
        Ok(directory)
    }

    fn password_space(&self, space: &str) -> Result<Id, LabError> {
        let id = self.filter_space(space)?;
        if self.is_isolated() && id != HOME {
            return Err(LabError::Space);
        }
        Ok(id)
    }

    pub fn password_settings(&self, space: &str) -> Result<PasswordSettings, LabError> {
        let id = self.password_space(space)?;
        let directory = self.password_directory()?;
        let (local, cache, generation) = self.password_local()?;
        let shared = available(&directory)?;
        let own = if self.is_isolated() {
            available(&self.client)?
        } else {
            shared.clone()
        };
        let settings = &own.spaces.get(&id).ok_or(LabError::Space)?.passwords;
        let mut access = settings
            .access
            .value
            .clone()
            .unwrap_or(if self.is_isolated() {
                PasswordAccess::Off
            } else {
                PasswordAccess::All
            });
        // The child stream can retain references to retired accounts. Never
        // offer them to the editor or send them back with a later selection.
        if let PasswordAccess::Only(ids) = &mut access {
            ids.retain(|id| {
                shared
                    .password_accounts
                    .get(id)
                    .is_some_and(|field| field.value.is_some())
            });
            if ids.is_empty() {
                access = PasswordAccess::Off;
            }
        }
        let mut accounts = Vec::new();
        let mut allowed = Vec::new();
        for (&id, field) in &shared.password_accounts {
            let Some(selector) = &field.value else {
                continue;
            };
            accounts.push(PasswordAccount {
                id,
                name: selector.name.clone(),
                confirmed: local.confirmed.get(&id) == Some(&field.revision),
                revision: field.revision,
            });
            if selector.name.is_some()
                && match &access {
                    PasswordAccess::Off => false,
                    PasswordAccess::All => true,
                    PasswordAccess::Only(ids) => ids.contains(&id),
                }
            {
                allowed.push(id);
            }
        }
        let exclusions = settings
            .exclusions
            .iter()
            .filter(|(_, field)| field.value)
            .map(|(key, _)| key.clone())
            .collect();
        Ok(PasswordSettings {
            partition: self.files.binding.stream.scope,
            space: id,
            exclusions_at: settings.exclusions.values().map(|f| f.revision).collect(),
            accounts,
            allowed,
            access,
            revision: settings.access.revision,
            exclusions,
            suggest_saves: local.suggest_saves,
            cache: cache.mode,
            epoch: cache.epoch,
            generation,
        })
    }

    fn edit_password_account(
        &self,
        id: Id,
        prior: Option<Id>,
        selector: Option<PasswordSelector>,
    ) -> Result<(), LabError> {
        if self.is_isolated() {
            return Err(LabError::Space);
        }
        let directory = self.password_directory()?;
        if let Some(name) = selector.as_ref().and_then(|s| s.name.as_ref())
            && name.chars().count() > 120
        {
            return Err(LabError::NameTooLong);
        }
        let device = self.password_device.as_ref().ok_or(LabError::Profile)?;
        {
            let _writer = device.writes.lock().map_err(|_| LabError::Save)?;
            directory
                .edit_with(LOCAL, |_, local: &mut Local| {
                    local.confirmed.remove(&id);
                    Ok(Command::Password(PasswordEdit::Account {
                        id,
                        prior,
                        selector,
                    }))
                })
                .map_err(save_error)?;
            if let Some(state) = device
                .unlocked
                .write()
                .map_err(|_| LabError::Locked)?
                .as_mut()
            {
                state.local.confirmed.remove(&id);
            }
        }
        self.prune_password_hints();
        Ok(())
    }

    pub fn add_password_account(&self, name: Option<String>) -> Result<Id, LabError> {
        let id = Id::new_v4();
        self.edit_password_account(id, None, Some(PasswordSelector { name }))?;
        Ok(id)
    }

    pub fn rename_password_account(
        &self,
        id: Id,
        prior: Id,
        name: Option<String>,
    ) -> Result<(), LabError> {
        self.edit_password_account(id, Some(prior), Some(PasswordSelector { name }))
    }

    pub fn remove_password_account(&self, id: Id, prior: Id) -> Result<(), LabError> {
        self.edit_password_account(id, Some(prior), None)
    }

    pub fn confirm_password_account(&self, id: Id, prior: Id) -> Result<(), LabError> {
        let directory = self.password_directory()?;
        let shared = available(&directory)?;
        if !shared.password_accounts.get(&id).is_some_and(|field| {
            field.value.as_ref().is_some_and(|s| s.name.is_some()) && field.revision == prior
        }) {
            return Err(LabError::Changed);
        }
        if self.is_isolated() && !self.password_settings("")?.allowed.contains(&id) {
            return Err(LabError::Space);
        }
        self.update_password_local(|local| {
            local.confirmed.retain(|account, revision| {
                shared
                    .password_accounts
                    .get(account)
                    .is_some_and(|field| field.revision == *revision && field.value.is_some())
            });
            local.confirmed.insert(id, prior);
        })
    }

    pub fn set_password_suggestions(&self, on: bool) -> Result<(), LabError> {
        self.update_password_local(|local| local.suggest_saves = on)
    }

    pub fn set_password_access(
        &self,
        space: &str,
        prior: Id,
        access: PasswordAccess,
    ) -> Result<(), LabError> {
        let space = self.password_space(space)?;
        let directory = self.password_directory()?;
        let shared = available(&directory)?;
        available(&self.client)?;
        if let PasswordAccess::Only(ids) = &access
            && ids.iter().any(|id| {
                shared
                    .password_accounts
                    .get(id)
                    .is_none_or(|f| f.value.is_none())
            })
        {
            return Err(LabError::Changed);
        }
        self.client
            .edit(Command::Password(PasswordEdit::Access {
                space,
                prior,
                access,
            }))
            .map_err(save_error)?;
        self.prune_password_hints();
        Ok(())
    }

    pub fn set_password_save_excluded(
        &self,
        space: &str,
        url: &str,
        excluded: bool,
    ) -> Result<(), LabError> {
        self.set_password_save_excluded_key(
            space,
            &password_site(url).ok_or(LabError::Address)?,
            excluded,
        )
    }

    pub fn set_password_save_excluded_key(
        &self,
        space: &str,
        key: &str,
        excluded: bool,
    ) -> Result<(), LabError> {
        self.password_directory()?;
        if excluded {
            let host = key.strip_prefix('=').unwrap_or(key);
            if password_site(&format!("https://{host}/")).as_deref() != Some(key) {
                return Err(LabError::Address);
            }
        }
        let space = self.password_space(space)?;
        let model = available(&self.client)?;
        let current = model
            .spaces
            .get(&space)
            .ok_or(LabError::Space)?
            .passwords
            .exclusions
            .get(key);
        if current.is_some_and(|field| field.value) == excluded {
            return Ok(());
        }
        self.client
            .edit(Command::Password(PasswordEdit::Exclusion {
                space,
                site: key.into(),
                prior: current.map(|field| field.revision),
                excluded,
            }))
            .map_err(save_error)?;
        Ok(())
    }
}
