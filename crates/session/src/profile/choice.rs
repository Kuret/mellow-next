//! A profile switch reopens another database. It never republishes local tabs
//! or reparents live renderers. Only the user's explicit choice is remembered.
use super::{LOCAL, PAIRED, Session, Storage};
use crate::LabError;
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
    sync::Arc,
};

const CHOICE: &str = "active-profile";

pub(super) fn selected(dir: &Path, storage: &Storage) -> Result<bool> {
    let path = dir.join(CHOICE);
    let fallback = || dir.join(PAIRED).try_exists().map_err(Into::into);
    if !matches!(storage, Storage::Device(_)) {
        return fallback();
    }
    let metadata = match path.symlink_metadata() {
        Ok(info) => info,
        Err(e) if e.kind() == ErrorKind::NotFound => return fallback(),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file() && metadata.len() <= 6,
        "Invalid profile choice."
    );
    let paired = match fs::read(&path)?.as_slice() {
        b"local" => false,
        b"linked" => true,
        _ => anyhow::bail!("Invalid profile choice."),
    };
    // Never silently fall back to a different profile on a partial restore.
    ensure!(
        dir.join(if paired { PAIRED } else { LOCAL }).try_exists()?,
        "The selected profile is missing."
    );
    Ok(paired)
}

fn remember(dir: &Path, paired: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(if paired { b"linked" } else { b"local" })?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(CHOICE))?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[uniffi::export]
impl Session {
    pub fn can_switch_profile(&self) -> bool {
        !self.is_isolated()
            && matches!(self.files.storage, Storage::Device(_))
            && self.client.snapshot().model.is_some()
            && self
                .files
                .directory
                .join(PAIRED)
                .try_exists()
                .unwrap_or(false)
    }

    /// The caller checks open drafts and retires the old window only on success.
    /// The old profile may have durable unsent changes. Its outbox resumes the
    /// next time it is selected.
    pub fn switch_profile(&self) -> Result<Arc<Self>, LabError> {
        let _guard = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        if !self.can_switch_profile() {
            return Err(LabError::Profile);
        }
        let dir = &self.files.directory;
        let storage = self.files.storage.clone();
        let other = (!self.paired).then(|| dir.join(PAIRED));
        let next = Self::load(dir, other, storage).map_err(|_| LabError::Profile)?;
        if self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        remember(dir, next.paired).map_err(|_| LabError::Save)?;
        self.client.invalidate_prepared_edits();
        // Drop the dormant sidebar immediately even when a native view
        // still holds the old session during its transition.
        self.local_copy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        Ok(Arc::new(next))
    }
}
