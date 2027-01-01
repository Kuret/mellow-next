//! A Zen snapshot is a one-way source of model commands. Keep only the
//! eligible plans in memory, and bind consent to the exact sidebar reviewed.
use crate::{LabError, Session, Sidebar, sidebar};
use mellow_model::{HOME, Id, Model};
use mellow_zen::{Error, Files, MAX_FILE_BYTES, Plan, Selection};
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
    Choose(Vec<Selection>),
    Review(Plan),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ZenPin {
    pub tab: String,
    pub essential: bool,
    pub pinned_url: String,
    pub current_url: String,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ZenSource {
    pub label: String,
    pub detail: String,
}

fn source_label(choice: &Selection) -> String {
    if let Some((index, name)) = &choice.uncontained_space {
        return format!("No container · Space {index} · {name}");
    }
    let container = choice.container.map(|c| format!("Container {c}"));
    let locked = choice
        .locked_space
        .as_ref()
        .map(|(index, name)| format!("Locked Space {index} · {name}"));
    locked
        .into_iter()
        .chain(container)
        .collect::<Vec<_>>()
        .join(" · ")
}

fn source_details(choice: &Selection) -> ZenSource {
    let s = choice.plan.summary();
    let mut parts = Vec::new();
    if let Some(value) = counts(
        "New items",
        &[
            (s.tabs, "tab"),
            (s.essentials, "Essential"),
            (s.folders, "folder"),
        ],
    ) {
        parts.push(value);
    }
    if s.existing > 0 {
        parts.push(format!("{} already imported", s.existing));
    }
    if parts.is_empty() {
        parts.push("No tabs to import".to_owned());
    }
    ZenSource {
        label: source_label(choice),
        detail: parts.join(" · "),
    }
}

#[derive(Clone, Debug, Default, uniffi::Record)]
pub struct ZenReport {
    pub destination: Option<String>,
    pub source: Option<String>,
    pub sources: Vec<ZenSource>,
    pub ticket: String,
    pub can_import: bool,
    pub paired: bool,
    pub collected_ms: Option<u64>,
    pub open_tabs: Option<u32>,
    pub open_collected_ms: Option<u64>,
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
    fn publish(
        self,
        session: &Session,
        active: &mut Option<Draft>,
        source: Option<String>,
    ) -> Result<ZenReport, LabError> {
        let paired = session.paired;
        let destination = if session.is_isolated() {
            Some(
                self.base
                    .spaces
                    .get(&HOME)
                    .ok_or(LabError::ZenChanged)?
                    .name
                    .value
                    .clone(),
            )
        } else {
            None
        };
        let report = match &self.stage {
            Stage::Reading => return Err(LabError::ZenChanged),
            Stage::Choose(items) => ZenReport {
                ticket: self.ticket.clone(),
                paired,
                destination,
                sources: items.iter().map(source_details).collect(),
                ..Default::default()
            },
            Stage::Review(plan) => self.report(plan, paired, destination, source),
        };
        if report.can_import || !report.sources.is_empty() {
            *active = Some(self);
        }
        Ok(report)
    }

    fn report(
        &self,
        plan: &Plan,
        paired: bool,
        destination: Option<String>,
        source: Option<String>,
    ) -> ZenReport {
        let s = plan.summary();
        ZenReport {
            destination,
            source,
            sources: vec![],
            ticket: self.ticket.clone(),
            can_import: !plan.is_empty(),
            paired,
            collected_ms: s.collected_ms,
            open_tabs: s.open_tabs.map(|file| file.tabs),
            open_collected_ms: s.open_tabs.and_then(|file| file.collected_ms),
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
                    essential: p.essential,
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
    // sidebar index, client. A slow file picker or decoder must never hold up a lock.
    pub(super) fn lock_client(&self) -> Result<(), LabError> {
        let mut active = self.zen.lock().unwrap_or_else(|e| e.into_inner());
        *active = None;
        let mut copy = self.local_copy.lock().unwrap_or_else(|e| e.into_inner());
        *copy = None;
        let mut index = self.sidebar_index.lock().unwrap_or_else(|e| e.into_inner());
        *index = Default::default();
        let locked = self.client.lock();
        // After the lock: whoever fills these again checks it first.
        self.invalidate_passwords();
        self.forget_filters();
        locked.map_err(|_| LabError::Save)
    }

    // Opening a remote Space for the first time starts a replay. Capturing
    // the placeholder sidebar here would invalidate the review as soon as
    // its actual name or the first imported tab arrives. Wait off the UI
    // thread without holding grant or review locks. An unavailable relay
    // must not prevent a local review. Commit checks the reviewed destination.
    fn catch_up_for_import(&self) {
        use mellow_sync::Connection;
        use std::time::Duration;
        if !self.paired
            || !self.is_isolated()
            || !self.client.network_enabled()
            || tokio::runtime::Handle::try_current().is_ok()
        {
            return;
        }
        let mut view = self.client.subscribe();
        let pending = |s: &mellow_sync::Snapshot| {
            s.model.is_some()
                && matches!(s.connection, Connection::Offline | Connection::Connecting)
        };
        if pending(&view.borrow()) {
            self._runtime.block_on(async {
                let _ =
                    tokio::time::timeout(Duration::from_secs(1), view.wait_for(|s| !pending(s)))
                        .await;
            });
        }
    }

    fn review_snapshot(
        &self,
        replacing: Option<&str>,
        read: impl FnOnce() -> Result<Files, LabError>,
    ) -> Result<ZenReport, LabError> {
        self.require_unlocked()?;
        let ticket = replacing
            .map(str::to_owned)
            .unwrap_or_else(|| Id::new_v4().to_string());
        {
            let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
            if replacing.is_some() {
                // A failed second selection leaves the first review usable.
                // Cancellation, a lock or another review still wins the race.
                if !active
                    .as_ref()
                    .is_some_and(|d| d.ticket == ticket && !matches!(d.stage, Stage::Reading))
                {
                    return Err(LabError::ZenChanged);
                }
            } else {
                let base = self
                    .client
                    .snapshot()
                    .model
                    .clone()
                    .ok_or(LabError::Locked)?;
                *active = Some(Draft {
                    ticket: ticket.clone(),
                    base,
                    stage: Stage::Reading,
                });
            }
        }
        self.catch_up_for_import();
        self.require_unlocked()?;
        let base = self
            .client
            .snapshot()
            .model
            .clone()
            .ok_or(LabError::Locked)?;
        let namespace = self.files.binding.stream.scope;
        let result = read().and_then(|bytes| {
            if self.is_isolated() {
                mellow_zen::isolated(bytes, namespace, &base, self.is_protected())
                    .map(Stage::Choose)
            } else {
                mellow_zen::prepare(bytes, namespace, &base).map(Stage::Review)
            }
            .map_err(import_error)
        });

        self.require_unlocked()?;
        let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
        if !active.as_ref().is_some_and(|d| d.ticket == ticket) {
            return Err(LabError::ZenChanged);
        }
        if result.is_err() && replacing.is_none() {
            *active = None;
        }
        let stage = result?;
        let mut draft = active.take().ok_or(LabError::ZenChanged)?;
        if replacing.is_some() {
            draft.ticket = Id::new_v4().to_string();
        }
        draft.base = base;
        draft.stage = stage;
        draft.publish(self, &mut active, None)
    }

    /// File selection is explicit. Never search a profile directory or open
    /// adjacent session databases. Bound both the metadata and the read.
    pub fn review_zen_file(&self, path: &Path) -> Result<ZenReport, LabError> {
        self.review_zen_paths(&[path], None)
    }

    pub fn review_zen_paths(
        &self,
        paths: &[&Path],
        replacing: Option<&str>,
    ) -> Result<ZenReport, LabError> {
        self.review_snapshot(replacing, || match paths {
            [file] if replacing.is_none() => Ok(Files::from(read_file(file)?)),
            [first, second] => {
                let mut a = Zeroizing::new(read_file(first)?);
                let b = read_file(second)?;
                Ok(Files::pair(std::mem::take(&mut *a), b))
            }
            _ => Err(LabError::ZenFiles(Error::Mismatch)),
        })
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, LabError> {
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

    if bytes.len() > MAX_FILE_BYTES {
        return Err(LabError::ZenSize);
    }
    Ok(std::mem::take(&mut *bytes))
}

fn import_error(error: Error) -> LabError {
    match error {
        Error::Size => LabError::ZenSize,
        Error::Format | Error::Compression => LabError::ZenFormat,
        Error::Limit => LabError::ZenLimit,
        Error::MissingSidebar | Error::Mismatch | Error::CombinedSize => LabError::ZenFiles(error),
    }
}

#[uniffi::export]
impl Session {
    pub fn review_zen(&self, bytes: Vec<u8>) -> Result<ZenReport, LabError> {
        let files = Files::from(bytes);
        self.review_snapshot(None, || Ok(files))
    }

    pub fn review_zen_pair(
        &self,
        first: Vec<u8>,
        second: Vec<u8>,
        replacing: Option<String>,
    ) -> Result<ZenReport, LabError> {
        let files = Files::pair(first, second);
        self.review_snapshot(replacing.as_deref(), || Ok(files))
    }

    /// Commit requires a second, fresh ticket. Neither the chooser nor a
    /// second window can turn an unreviewed container into an import.
    pub fn select_zen_source(&self, ticket: String, index: u32) -> Result<ZenReport, LabError> {
        self.require_unlocked()?;
        let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
        let index = index as usize;
        if !active.as_ref().is_some_and(|d| {
            d.ticket == ticket && matches!(&d.stage,Stage::Choose(c) if index<c.len())
        }) {
            return Err(LabError::ZenChanged);
        }
        let mut draft = active.take().ok_or(LabError::ZenChanged)?;
        let Stage::Choose(mut choices) = draft.stage else {
            return Err(LabError::ZenChanged);
        };
        let selected = choices.swap_remove(index);
        let current = self.client.snapshot();
        if !current
            .model
            .as_deref()
            .is_some_and(|now| selected.plan.still_applies(&draft.base, now))
        {
            return Err(LabError::ZenChanged);
        }
        let label = source_label(&selected);
        draft.ticket = Id::new_v4().to_string();
        draft.stage = Stage::Review(selected.plan);
        draft.publish(self, &mut active, Some(label))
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
        self.require_unlocked()?;
        let mut active = self.zen.lock().map_err(|_| LabError::Save)?;
        if !active
            .as_ref()
            .is_some_and(|d| d.ticket == ticket && matches!(&d.stage, Stage::Review(_)))
        {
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
                if !plan.still_applies(&draft.base, model) {
                    error = LabError::ZenChanged;
                    anyhow::bail!("Stale Zen review.");
                }
                // Recovery shows the sidebar as it was at commit, including
                // those newer pages, never the older reviewed copy.
                Ok((plan.into_commands(&requested), Some(model.clone())))
            })
            .map_err(|_| error)?;
        Ok(space.to_string())
    }

    /// Read-only, device-local view. Never replace a live synchronized list
    /// with a stale snapshot or broadcast compensating deletes.
    pub fn before_import(&self, space: String) -> Result<Option<Sidebar>, LabError> {
        self.require_unlocked()?;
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
            replaying: false,
            held: None,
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
        self.require_unlocked()?;
        self.client
            .forget_local(BEFORE_IMPORT..=BEFORE_IMPORT)
            .map_err(|_| LabError::Save)
    }
}
#[cfg(test)]
mod tests;
