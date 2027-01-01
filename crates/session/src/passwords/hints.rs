//! Sealed, replaceable, local files. The session does not interpret tags.
//! Both the filename and the keys change when either grant is replaced.
use super::{Choice, Device, PasswordCache, PasswordSettings, save_error};
use crate::{Files, Id, LabError, Session, private_directory, storage::Storage};
use mellow_sync::{Connection, PasswordHintKeys, Snapshot};
use mellow_wire::Stop;
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};
use zeroize::Zeroizing;

const LIMIT: usize = 8 * 1024 * 1024;
const MAX_FILE: usize = LIMIT + 40; // nonce and authenticator

fn partition(scope: Id) -> Id {
    Id::new_v5(&scope, b"password-hints")
}

fn grant(scope: Id, space: Id, access: Id) -> Id {
    Id::new_v5(&scope, Id::new_v5(&space, access.as_bytes()).as_bytes())
}

fn selector(settings: &PasswordSettings, account: Id) -> Result<Id, LabError> {
    settings
        .accounts
        .iter()
        .find(|a| a.id == account && a.confirmed && settings.allowed.contains(&account))
        .map(|a| a.revision)
        .ok_or(LabError::Changed)
}

/// Fails while the cache is off, so nothing can name or open an index.
fn index(settings: &PasswordSettings, account: Id) -> Result<Id, LabError> {
    Choice {
        mode: settings.cache,
        epoch: settings.epoch,
    }
    .selector(selector(settings, account)?)
    .ok_or(LabError::Changed)
}

impl Device {
    pub(crate) fn for_files(files: &Files) -> Option<Arc<Self>> {
        if !matches!(files.storage, Storage::Device(_)) {
            return None;
        }
        let hints = files.database().with_extension("hints");
        Some(Arc::new(Self {
            has_hints: hints.exists().into(),
            hints,
            ..Default::default()
        }))
    }

    fn path(&self, settings: &PasswordSettings, account: Id) -> Result<PathBuf, LabError> {
        let scope = partition(settings.partition);
        let account = Id::new_v5(&scope, index(settings, account)?.as_bytes());
        let access = grant(scope, settings.space, settings.revision);
        Ok(self.hints.join(format!("{scope}.{account}.{access}")))
    }

    pub(super) fn directory(&self) -> Result<(), LabError> {
        if self.hints.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            Ok(())
        } else {
            Err(LabError::Save)
        }
    }

    fn choice(&self) -> Option<Choice> {
        let slot = self.unlocked.read().unwrap_or_else(|e| e.into_inner());
        slot.as_ref().map(|state| state.cache)
    }
}

// Hold only opaque revisions between notifications, never a model or a key.
// A parent can retire an account's files even if the child is still locked.
#[derive(PartialEq)]
struct Revisions {
    accounts: Option<Vec<Id>>,
    spaces: Vec<(Id, Id)>,
}

impl Revisions {
    /// Without a choice, between an unlock and loading it, no account can be
    /// matched with its files. Loading prunes again.
    fn current(view: &Snapshot, root: bool, choice: Option<Choice>) -> Option<Self> {
        if view.connection == Connection::Paused(Stop::Access) {
            return Some(Self {
                accounts: root.then(Vec::new),
                spaces: vec![],
            });
        }
        let model = view.model.as_ref()?;
        if view.replaying {
            return None;
        }
        Some(Self {
            accounts: choice.filter(|_| root).map(|choice| {
                model
                    .password_accounts
                    .values()
                    .filter(|f| f.value.is_some())
                    .filter_map(|f| choice.selector(f.revision))
                    .collect()
            }),
            spaces: model
                .spaces
                .iter()
                .map(|(id, s)| (*id, s.passwords.access.revision))
                .collect(),
        })
    }

    fn prune(&self, device: &Device, own: Id) {
        if device.directory().is_err() {
            return;
        }
        let Ok(entries) = fs::read_dir(&device.hints) else {
            return;
        };
        for file in entries.flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            let mut ids = name.split('.').map(str::parse::<Id>);
            let (Some(Ok(scope)), Some(Ok(account)), Some(Ok(access)), None) =
                (ids.next(), ids.next(), ids.next(), ids.next())
            else {
                continue;
            };
            let retired = self.accounts.as_ref().is_some_and(|active| {
                !active
                    .iter()
                    .any(|rev| Id::new_v5(&scope, rev.as_bytes()) == account)
            });
            let replaced = scope == own
                && !self
                    .spaces
                    .iter()
                    .any(|&(space, rev)| grant(scope, space, rev) == access);
            if retired || replaced {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

impl Session {
    pub(crate) fn lock_passwords(&self) {
        self.invalidate_passwords();
        if !self.is_isolated()
            && let Some(device) = &self.password_device
        {
            device
                .unlocked
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
    }

    pub(crate) fn watch_password_hints(&self) {
        let Some(device) = &self.password_device else {
            return;
        };
        let weak = Arc::downgrade(device);
        let scope = partition(self.files.binding.stream.scope);
        let root = !self.is_isolated();
        let mut updates = self.client.subscribe();
        self._runtime.spawn(async move {
            let mut last = None;
            loop {
                {
                    let Some(device) = weak.upgrade() else { break };
                    updates.mark_unchanged();
                    if device.has_hints.load(Ordering::Acquire) {
                        let Ok(_writer) = device.writes.lock() else {
                            break;
                        };
                        let choice = device.choice();
                        let current =
                            Revisions::current(&updates.borrow_and_update(), root, choice);
                        if current != last {
                            if let Some(active) = &current {
                                active.prune(&device, scope);
                            }
                            last = current;
                        }
                    }
                }
                if updates.changed().await.is_err() {
                    break;
                }
            }
        });
    }

    pub(super) fn prune_password_hints(&self) {
        if let Some(device) = &self.password_device
            && device.has_hints.load(Ordering::Acquire)
            && let Ok(_writer) = device.writes.lock()
            && let Some(active) = Revisions::current(
                &self.client.snapshot(),
                !self.is_isolated(),
                device.choice(),
            )
        {
            active.prune(device, partition(self.files.binding.stream.scope));
        }
    }

    fn hint_device(&self) -> Result<&Device, LabError> {
        self.password_device.as_deref().ok_or(LabError::Profile)
    }

    fn hint_keys(
        &self,
        settings: &PasswordSettings,
        account: Id,
    ) -> Result<PasswordHintKeys, LabError> {
        let revision = index(settings, account)?;
        let key = self
            .hint_device()?
            .unlocked
            .read()
            .map_err(|_| LabError::Locked)?;
        self.client
            .password_hint_keys(
                &key.as_ref().ok_or(LabError::Locked)?.hint_key,
                settings.space,
                account,
                revision,
                settings.revision,
            )
            .map_err(save_error)
    }

    pub fn password_hint_key(
        &self,
        space: &str,
        account: Id,
    ) -> Result<Zeroizing<[u8; 32]>, LabError> {
        let settings = self.password_settings(space)?;
        let keys = self.hint_keys(&settings, account)?;
        if self.password_settings(space)? != settings {
            return Err(LabError::Changed);
        }
        Ok(keys.tags())
    }

    #[cfg(test)]
    pub(super) fn hint_path(&self, space: &str, account: Id) -> Result<PathBuf, LabError> {
        self.hint_device()?
            .path(&self.password_settings(space)?, account)
    }

    pub fn password_hints(&self, space: &str, account: Id) -> Result<Option<Vec<u8>>, LabError> {
        let settings = self.password_settings(space)?;
        let device = self.hint_device()?;
        if settings.cache == PasswordCache::Off {
            return selector(&settings, account).map(|_| None);
        }
        let path = device.path(&settings, account)?;
        if !path.try_exists().map_err(|_| LabError::Save)? {
            return Ok(None);
        }
        device.directory()?;
        let info = path.symlink_metadata().map_err(|_| LabError::Save)?;
        if !info.is_file() || info.len() > MAX_FILE as u64 {
            return Err(LabError::Save);
        }
        let mut sealed = Vec::new();
        fs::File::open(path)
            .and_then(|f| f.take(MAX_FILE as u64 + 1).read_to_end(&mut sealed))
            .map_err(|_| LabError::Save)?;
        if sealed.len() > MAX_FILE {
            return Err(LabError::Save);
        }
        let bytes = self
            .hint_keys(&settings, account)?
            .open(&sealed)
            .map_err(save_error)?;
        if self.password_settings(space)? != settings {
            return Err(LabError::Changed);
        }
        Ok(Some(bytes))
    }

    pub fn clear_password_hints(&self, space: &str, account: Id) -> Result<(), LabError> {
        let device = self.hint_device()?;
        let _writer = device.writes.lock().map_err(|_| LabError::Save)?;
        let settings = self.password_settings(space)?;
        if settings.cache == PasswordCache::Off {
            selector(&settings, account)?;
            self.invalidate_passwords();
            return device.sweep();
        }
        let path = device.path(&settings, account)?;
        self.invalidate_passwords();
        if !device.hints.try_exists().map_err(|_| LabError::Save)? {
            return Ok(());
        }
        device.directory()?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            _ => Err(LabError::Save),
        }
    }

    pub fn save_password_hints(
        &self,
        space: &str,
        account: Id,
        bytes: &[u8],
    ) -> Result<(), LabError> {
        let expected = self.password_settings(space)?;
        self.save_password_hints_if_current(space, account, bytes, &expected)
    }

    pub fn save_password_hints_if_current(
        &self,
        space: &str,
        account: Id,
        bytes: &[u8],
        expected: &PasswordSettings,
    ) -> Result<(), LabError> {
        if bytes.len() > LIMIT || self.password_settings(space)? != *expected {
            return Err(LabError::Changed);
        }
        let device = self.hint_device()?;
        let path = device.path(expected, account)?;
        let sealed = self
            .hint_keys(expected, account)?
            .seal(bytes)
            .map_err(save_error)?;
        private_directory(&device.hints).map_err(save_error)?;
        device.directory()?;
        let mut temp =
            tempfile::NamedTempFile::new_in(&device.hints).map_err(|_| LabError::Save)?;
        temp.write_all(&sealed)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| LabError::Save)?;

        // Hold both publication guards only for the final rename. A peer
        // change during encryption cannot reinstall a retired index.
        let _writer = device.writes.lock().map_err(|_| LabError::Save)?;
        let directory = self.password_directory()?;
        let own = self.client.subscribe();
        let shared = self.is_isolated().then(|| directory.subscribe());
        let before = own.borrow().clone();
        let parent = shared.as_ref().map(|s| s.borrow().clone());
        if self.password_settings(space)? != *expected {
            return Err(LabError::Changed);
        }
        let current = own.borrow();
        let inherited = shared.as_ref().map(|s| s.borrow());
        if !Arc::ptr_eq(&before, &current)
            || parent
                .zip(inherited.as_ref())
                .is_some_and(|(was, now)| !Arc::ptr_eq(&was, now))
        {
            return Err(LabError::Changed);
        }
        temp.persist(path).map_err(|_| LabError::Save)?;
        device.has_hints.store(true, Ordering::Release);
        Ok(())
    }
}
