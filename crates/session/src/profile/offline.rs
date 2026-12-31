//! A linked profile can review this installation's ordinary offline tabs.
//! Do not boot another browser: that would also open its child streams.
use super::{LOCAL, Session, choice};
use crate::LabError;
use anyhow::{Result, ensure};
use mellow_model::{Id, Model};
use mellow_sync::{Key, Replica};
use std::fs::File;
use std::sync::Arc;

pub(crate) struct OfflineView {
    // Exclude the local writer until the snapshot or confirmation is complete.
    _guard: File,
    pub scope: Id,
    pub model: Arc<Model>,
}

#[uniffi::export]
impl Session {
    pub fn can_copy_local_tabs(&self) -> bool {
        self.paired
            && self.client.is_personal_root()
            && self.can_switch_profile()
            && self
                .files
                .directory
                .join(LOCAL)
                .symlink_metadata()
                .is_ok_and(|info| info.is_file())
    }
}

impl Session {
    pub(crate) fn read_offline_tabs(&self) -> Result<OfflineView, LabError> {
        if !self.can_copy_local_tabs() {
            return Err(LabError::LocalProfile);
        }
        self.read_offline_view().map_err(|_| LabError::LocalProfile)
    }

    fn read_offline_view(&self) -> Result<OfflineView> {
        let files = &self.files;
        let dir = &files.directory;
        let profile = files.storage.load(&dir.join(LOCAL), false, false)?.profile;
        let binding = profile.binding;
        ensure!(
            profile.token.is_empty()
                && !binding.device.is_nil()
                && !binding.stream.scope.is_nil()
                && binding.device != files.binding.device
                && binding.stream.scope != files.binding.stream.scope,
            "Expected an independent offline profile."
        );
        // SQLite's NOFOLLOW also rejects aliases in the parent path (notably
        // /var on Apple systems). Resolve the profile directory once, leaving
        // the database and writer lease themselves subject to their checks.
        #[cfg(unix)]
        let dir = &dir.canonicalize()?;
        let path = dir.join(format!("{}.sqlite", binding.device));
        let lease = path.with_extension("sqlite-writer");
        ensure!(lease.symlink_metadata()?.is_file(), "Missing writer lease.");
        let guard = File::open(lease)?;
        guard.try_lock_shared()?;
        ensure!(
            choice::selected(dir, &files.storage)?,
            "Inactive destination."
        );
        let model = Replica::read_offline_model(&path, binding, Key::decode(&profile.key)?)?;
        Ok(OfflineView {
            _guard: guard,
            scope: binding.stream.scope,
            model,
        })
    }
}
