//! A Zen snapshot is a one-way source of ordinary commands. Keep only the
//! projected plan in memory, and bind consent to the exact sidebar reviewed.
use crate::{LabError, Session, Sidebar, sidebar};
use mellow_model::{HOME, Id, Model};
use mellow_zen::{Error, MAX_FILE_BYTES, Plan};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path, sync::Arc};
use zeroize::Zeroizing;

const BEFORE_IMPORT: u32 = 36;

pub(super) struct Draft {
    ticket: String,
    base: Arc<Model>,
    stage: Stage,
}

enum Stage {
    Reading,
    Review(Plan),
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ZenPin {
    pub tab: String,
    pub pinned_url: String,
    pub current_url: String,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ZenReport {
    pub ticket: String,
    pub can_import: bool,
    pub paired: bool,
    pub collected_ms: Option<u64>,
    pub only_pins: bool,
    pub spaces: u32,
    pub folders: u32,
    pub tabs: u32,
    pub essentials: u32,
    pub splits: u32,
    pub existing: u32,
    pub protected_spaces: u32,
    pub protected_tabs: u32,
    pub skipped_spaces: u32,
    pub skipped_folders: u32,
    pub skipped_tabs: u32,
    pub skipped_splits: u32,
    pub placeholders: u32,
    pub pins: Vec<ZenPin>,
    pub protected_note: Option<String>,
    pub skipped_note: Option<String>,
}

fn counts(reason: &str, values: &[(u32, &str)]) -> Option<String> {
    let details: Vec<_> = values
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(n, name)| format!("{n} {name}{}", if *n == 1 { "" } else { "s" }))
        .collect();
    (!details.is_empty()).then(|| format!("{reason} · {}", details.join(" · ")))
}

impl Draft {
    fn report(&self, plan: &Plan, paired: bool) -> ZenReport {
        let s = plan.summary();
        ZenReport {
            ticket: self.ticket.clone(),
            can_import: !plan.is_empty(),
            paired,
            collected_ms: s.collected_ms,
            only_pins: s.only_pins,
            spaces: s.spaces,
            folders: s.folders,
            tabs: s.tabs,
            essentials: s.essentials,
            splits: s.splits,
            existing: s.existing,
            protected_spaces: s.protected_spaces,
            protected_tabs: s.protected_tabs,
            skipped_spaces: s.skipped_spaces,
            skipped_folders: s.skipped_folders,
            skipped_tabs: s.skipped_tabs,
            skipped_splits: s.skipped_splits,
            placeholders: s.placeholders,
            protected_note: counts(
                "Skipped private, locked or container data",
                &[(s.protected_spaces, "Space"), (s.protected_tabs, "tab")],
            ),
            skipped_note: counts(
                "Unsupported or incomplete items skipped",
                &[
                    (s.skipped_spaces, "Space"),
                    (s.skipped_folders, "folder"),
                    (s.skipped_tabs, "tab"),
                    (s.skipped_splits, "split"),
                ],
            ),
            pins: plan
                .differences()
                .iter()
                .map(|p| ZenPin {
                    tab: p.tab.to_string(),
                    pinned_url: p.pinned_url.clone(),
                    current_url: p.current_url.clone(),
                })
                .collect(),
        }
    }
}

#[uniffi::export]
pub fn zen_file_limit() -> u32 {
    MAX_FILE_BYTES as u32
}

impl Session {
    // When there is also a password grant the lock order is grant, review,
    // client. A slow file picker or decoder must never hold up a lock.
    pub(super) fn lock_client(&self) -> Result<(), LabError> {
        let mut active = self.zen.lock().unwrap_or_else(|e| e.into_inner());
        *active = None;
        self.client.lock().map_err(|_| LabError::Save)
    }

    fn import_access(&self) -> Result<(), LabError> {
        if self.is_isolated() || self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        Ok(())
    }

    fn review_snapshot(
        &self,
        read: impl FnOnce() -> Result<Vec<u8>, LabError>,
    ) -> Result<ZenReport, LabError> {
        self.import_access()?;
        let ticket = Id::new_v4().to_string();
        let base = {
            let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
            let base = self
                .client
                .snapshot()
                .model
                .clone()
                .ok_or(LabError::Locked)?;
            *active = Some(Draft {
                ticket: ticket.clone(),
                base: base.clone(),
                stage: Stage::Reading,
            });
            base
        };
        let namespace = self.files.binding.stream.scope;
        let result = read()
            .and_then(|bytes| mellow_zen::prepare(bytes, namespace, &base).map_err(import_error));

        self.import_access()?;
        let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
        if !active.as_ref().is_some_and(|d| d.ticket == ticket) {
            return Err(LabError::ZenChanged);
        }
        let mut draft = active.take().ok_or(LabError::ZenChanged)?;
        let plan = result?;
        let report = draft.report(&plan, self.paired);
        if report.can_import {
            draft.stage = Stage::Review(plan);
            *active = Some(draft);
        }
        Ok(report)
    }

    /// File selection is explicit. Never search a profile directory or open
    /// adjacent session databases. Bound both the metadata and the read.
    pub fn review_zen_file(&self, path: &Path) -> Result<ZenReport, LabError> {
        self.review_snapshot(|| {
            let info = path.metadata().map_err(|_| LabError::ZenFormat)?;
            if !info.is_file() {
                return Err(LabError::ZenFormat);
            }
            if info.len() > MAX_FILE_BYTES as u64 {
                return Err(LabError::ZenSize);
            }
            let mut bytes = Zeroizing::new(Vec::new());
            File::open(path)
                .map_err(|_| LabError::ZenFormat)?
                .take(MAX_FILE_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| LabError::ZenFormat)?;

            Ok(std::mem::take(&mut *bytes))
        })
    }
}

fn import_error(error: Error) -> LabError {
    match error {
        Error::Size => LabError::ZenSize,
        Error::Format | Error::Compression => LabError::ZenFormat,
        Error::Limit => LabError::ZenLimit,
    }
}

#[uniffi::export]
impl Session {
    pub fn review_zen(&self, bytes: Vec<u8>) -> Result<ZenReport, LabError> {
        let mut bytes = Zeroizing::new(bytes);
        self.review_snapshot(|| Ok(std::mem::take(&mut *bytes)))
    }

    pub fn cancel_zen(&self, ticket: String) {
        if let Ok(mut active) = self.zen.lock()
            && active.as_ref().is_some_and(|d| d.ticket == ticket)
        {
            *active = None;
        }
    }

    /// The caller can only choose between destinations in this review.
    /// No URL, folder or command can be substituted by a shell callback.
    pub fn confirm_zen(
        &self,
        ticket: String,
        use_current: Vec<String>,
    ) -> Result<String, LabError> {
        let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
        if !active.as_ref().is_some_and(|d| d.ticket == ticket) {
            return Err(LabError::ZenChanged);
        }
        let draft = active.take().ok_or(LabError::ZenChanged)?;
        let Stage::Review(plan) = draft.stage else {
            return Err(LabError::ZenChanged);
        };
        let choices: BTreeSet<_> = plan.differences().iter().map(|p| p.tab).collect();
        let requested: BTreeSet<Id> = use_current
            .iter()
            .map(|s| s.parse())
            .collect::<Result<_, _>>()
            .map_err(|_| LabError::ZenChanged)?;
        if requested.len() != use_current.len() || !requested.is_subset(&choices) {
            return Err(LabError::ZenChanged);
        }
        let space = plan.first_space().unwrap_or(HOME);
        let mut error = LabError::ZenSave;
        self.client
            .edit_group_with(BEFORE_IMPORT, |model| {
                // Ordered receipts can replace the optimistic Arc with an
                // identical committed model. Only visible changes require review.
                if !std::ptr::eq(draft.base.as_ref(), model) && draft.base.as_ref() != model {
                    error = LabError::ZenChanged;
                    anyhow::bail!("Stale Zen review.");
                }
                Ok((plan.into_commands(&requested), Some(model.clone())))
            })
            .map_err(|_| error)?;
        Ok(space.to_string())
    }

    /// Read-only, device-local view. Never replace a live synchronized list
    /// with a stale snapshot or broadcast compensating deletes.
    pub fn before_import(&self, space: String) -> Result<Option<Sidebar>, LabError> {
        if self.is_isolated() || self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let Some(model) = self
            .client
            .read_local::<Option<Model>>(BEFORE_IMPORT)
            .map_err(|_| LabError::ZenRecovery)?
        else {
            return Ok(None);
        };
        model.validate().map_err(|_| LabError::ZenRecovery)?;
        let snapshot = mellow_sync::Snapshot {
            model: Some(Arc::new(model)),
            connection: mellow_sync::Connection::Offline,
            pending: 0,
            conflicts: 0,
            received: 0,
            applied: 0,
            last_edit: None,
            changed_at: std::time::Instant::now(),
        };
        Ok(Some(sidebar::sidebar(
            &snapshot,
            false,
            space.parse().unwrap_or(HOME),
        )))
    }

    pub fn forget_before_import(&self) -> Result<(), LabError> {
        self.client
            .forget_local(BEFORE_IMPORT..=BEFORE_IMPORT)
            .map_err(|_| LabError::Save)
    }
}
#[cfg(test)]
mod tests;
