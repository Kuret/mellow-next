//! What a website index may hold on this device. The choice has its own local
//! record: an earlier build rewrites `Local` without fields it doesn't know.
use super::{Device, save_error};
use crate::{Id, LabError, Session};
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, sync::atomic::Ordering};

pub(super) const SLOT: u32 = 51;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum PasswordCache {
    /// No index is stored, read or given a key.
    Off,
    /// Only keyed website tags.
    #[default]
    Websites,
    /// Website tags and usernames, in the same sealed file.
    Usernames,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub(super) struct Choice {
    pub mode: PasswordCache,
    /// Replaced by every switch. Nil until the first one, which keeps the
    /// names and keys of indexes from builds without this setting.
    pub epoch: Id,
}

impl Choice {
    /// An unreadable choice may have been Off or come from a later build.
    pub fn load(client: &crate::Client) -> Self {
        client.read_local(SLOT).unwrap_or(Self {
            mode: PasswordCache::Off,
            epoch: Id::nil(),
        })
    }

    /// Stands in for the account revision in file names and keys. The root can
    /// thus retire an index of a locked Space, and so can an earlier build.
    pub fn selector(self, revision: Id) -> Option<Id> {
        match self.mode {
            PasswordCache::Off => None,
            _ if self.epoch.is_nil() => Some(revision),
            _ => Some(Id::new_v5(&self.epoch, revision.as_bytes())),
        }
    }
}

impl Device {
    /// The caller holds `writes`. This includes unfinished temporary files,
    /// whose writers can no longer publish them.
    pub(super) fn sweep(&self) -> Result<(), LabError> {
        let clear = || {
            match self.hints.symlink_metadata() {
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
                _ => self.directory()?,
            }
            let mut result = Ok(());
            for file in fs::read_dir(&self.hints).map_err(|_| LabError::Save)? {
                let removed = file.and_then(|file| fs::remove_file(file.path()));
                if removed.is_err_and(|error| error.kind() != ErrorKind::NotFound) {
                    result = Err(LabError::Save);
                }
            }
            result
        };
        let result = clear();
        self.unswept.store(result.is_err(), Ordering::Release);
        result
    }
}

impl Session {
    /// Applies to every account and Space on this device, locked ones
    /// included, and never syncs. A switch retires all saved indexes. On a
    /// cleanup error the new choice is already active and the old files can
    /// no longer be read. Setting it again retries the cleanup.
    pub fn set_password_cache(&self, cache: PasswordCache) -> Result<(), LabError> {
        let directory = self.password_directory()?;
        let device = self.password_device.as_ref().ok_or(LabError::Profile)?;
        let _writer = device.writes.lock().map_err(|_| LabError::Save)?;
        if directory
            .read_local::<Choice>(SLOT)
            .is_ok_and(|saved| saved.mode == cache)
        {
            return if cache == PasswordCache::Off || device.unswept.load(Ordering::Acquire) {
                device.sweep()
            } else {
                Ok(())
            };
        }
        let choice = Choice {
            mode: cache,
            epoch: Id::new_v4(),
        };
        directory.replace_local(SLOT, &choice).map_err(save_error)?;
        {
            let mut slot = device.unlocked.write().map_err(|_| LabError::Locked)?;
            // A lock in the meantime is fine: the next unlock reads the record.
            if let Some(state) = slot.as_mut() {
                state.cache = choice;
            }
            self.invalidate_passwords();
        }
        device.sweep()
    }
}
