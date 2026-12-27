//! Native shells share the model and its durable edits. Only the local UI can open
//! a page. Updating the sidebar never starts an engine or fetches a remote URL.
pub mod document;
mod icons;
mod import;
mod protected;
pub use icons::SiteIcon;
pub use import::{ZenPin, ZenReport, zen_file_limit};
pub use protected::ProtectedEntry;
mod local;
pub use local::{Preferences, Recent};
mod layout;
pub use layout::{Layout, Region};
mod organize;
pub use organize::{DropTarget, TabMatch};
mod navigation;
pub use navigation::{
    Address, Visit, address, blocked_request, filter_domains, search_engines, web_address,
};
mod sidebar;
pub use sidebar::{Action, Row, Sidebar, SpaceInfo};

use anyhow::{Context, Result, ensure};
use mellow_model::Id;
use mellow_probe::Probe;
use mellow_sync::{Binding, Client, Key, Profile};
use mellow_wire::Stream;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::runtime::{Builder, Runtime};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum LabError {
    #[error("Could not open this test profile.")]
    Profile,
    #[error("Select a tab or folder.")]
    Select,
    #[error("Select a tab.")]
    Tab,
    #[error("Add a second tab to create a split.")]
    Pair,
    #[error("Add a folder above this item first.")]
    Folder,
    #[error("This item cannot move farther.")]
    Edge,
    #[error("Enter a name.")]
    Name,
    #[error("Shorten this name.")]
    NameTooLong,
    #[error("Unlock this test Space first.")]
    Locked,
    #[error("Could not save this edit.")]
    Save,
    #[error("Only HTTP and HTTPS web addresses can open here.")]
    Address,
    #[error("This tab or split changed. Try again.")]
    Changed,
    #[error("This Space is no longer available.")]
    Space,
    #[error("Move the tabs and folders out of this Space first.")]
    NotEmpty,
    #[error("Choose a shorter Space name.")]
    LongSpace,
    #[error("This item cannot move there.")]
    Destination,
    #[error("There are no recently closed tabs in this Space.")]
    NoClosed,
    #[error("Choose a password of 15 to 256 characters.")]
    PasswordLength,
    #[error("Couldn’t unlock this Space. Check the password and try again.")]
    SpacePassword,
    #[error("This Space is already open on this device. Lock it before trying again.")]
    SpaceBusy,
    #[error("Choose a copy of zen-sessions.jsonlz4 or a Zen session backup.")]
    ZenFormat,
    #[error("Choose a Zen snapshot up to 32 MB.")]
    ZenSize,
    #[error("This snapshot contains too many items.")]
    ZenLimit,
    #[error("The sidebar changed. Review the snapshot again.")]
    ZenChanged,
    #[error("Couldn’t save the import and its recovery copy. Your sidebar is unchanged.")]
    ZenSave,
    #[error("Couldn’t read the recovery copy.")]
    ZenRecovery,
}

#[derive(uniffi::Record)]
pub struct Page {
    pub id: String,
    pub url: String,
}

#[derive(uniffi::Record)]
pub struct Evidence {
    pub controls: u32,
    pub direct_hits: u32,
    pub redirect_starts: u32,
    pub redirect_hits: u32,
    pub ready: u32,
    pub clicks: u32,
    pub leaks: u32,
    pub video: u32,
    pub keystrokes: u32,
    pub stored: u32,
    pub cosmetic: u32,
    pub engine_major: u32,
}

#[derive(uniffi::Object)]
pub struct Session {
    client: Client,
    files: Files,
    access: protected::Access,
    zen: std::sync::Mutex<Option<import::Draft>>,
    paired: bool,
    probe: OnceLock<Option<Probe>>,
    started: Instant,
    _runtime: Arc<Runtime>,
    // Outlive the network runtime. A second writer could otherwise project
    // an outdated local counter or replay cursor over this database.
    _writer: fs::File,
}

struct Files {
    directory: PathBuf,
    source: PathBuf,
    binding: Binding,
}

impl Files {
    fn database(&self) -> PathBuf {
        self.directory
            .join(format!("{}.sqlite", self.binding.device))
    }
}

// Synthetic lab profiles only. The key stays on disk for re-opening a test session.
// Production key enrollment and password recovery are intentionally outside this API.
fn local_profile(path: &Path) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.create_new(true).write(true).open(path)?;
    let profile = Profile {
        endpoint: "ws://127.0.0.1:1/v1/live".into(),
        token: String::new(),
        key: Key::generate().encode(),
        binding: Binding {
            device: Id::new_v4(),
            stream: Stream {
                server: Id::new_v4(),
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            },
        },
    };
    serde_json::to_writer(&file, &profile)?;
    file.sync_all()?;
    Ok(())
}

fn profile_bytes(path: &Path) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    const LIMIT: u64 = 16 * 1024;
    ensure!(path.metadata()?.is_file(), "Choose a regular file.");
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    fs::File::open(path)?.take(LIMIT).read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() < LIMIT as usize,
        "Invalid profile size."
    );
    Ok(bytes)
}

fn read_profile(path: &Path) -> Result<Profile> {
    Ok(serde_json::from_slice(&profile_bytes(path)?)?)
}

fn private_directory(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    Ok(())
}

impl Session {
    fn test_server(&self) -> Result<&Probe, LabError> {
        if self.is_protected() {
            return Err(LabError::Locked);
        }
        self.probe
            .get_or_init(|| self._runtime.block_on(Probe::start()).ok())
            .as_ref()
            .ok_or(LabError::Profile)
    }

    pub fn desktop(dir: &Path, explicit: Option<PathBuf>) -> Result<Self> {
        let saved = dir.join("paired.mellow.json");
        let source = if explicit.is_none() && saved.try_exists()? {
            Some(saved)
        } else {
            explicit
        };
        Self::from_path(dir, source)
    }

    pub fn import_file(&self, path: &Path) -> Result<Arc<Self>> {
        ensure!(
            !self.is_protected() && !self.paired && self.client.snapshot().model.is_some(),
            "Choose an unlocked local profile."
        );
        let dir = self
            .files
            .directory
            .to_str()
            .context("Invalid data directory.")?;
        let mut bytes = profile_bytes(path)?;
        Ok(Self::import_profile(
            dir.to_owned(),
            std::mem::take(&mut *bytes),
        )?)
    }

    pub fn from_path(dir: &Path, source: Option<PathBuf>) -> Result<Self> {
        private_directory(dir)?;
        let paired = source.is_some();
        let source = source.unwrap_or_else(|| dir.join("local.mellow.json"));
        if !paired && !source.try_exists()? {
            local_profile(&source)?;
        }
        let profile = read_profile(&source)?;
        if paired {
            let b = profile.binding;
            ensure!(
                ![b.device, b.stream.scope, b.stream.epoch, b.stream.server]
                    .iter()
                    .any(Id::is_nil)
                    && profile.token.len() == 43
                    && profile
                        .token
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
                "Invalid device profile."
            );
        }
        let files = Files {
            directory: dir.to_owned(),
            source,
            binding: profile.binding,
        };
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mellow-network")
            .build()?;
        let credential = paired.then(|| protected::credential(&profile));
        let session = Self::with_client(files, paired, Arc::new(runtime), |db| {
            Client::start_with_network(db, profile, paired)
        })?;
        if let Some(credential) = credential {
            session.resume_locked_children(&credential);
        }
        Ok(session)
    }

    fn with_client(
        files: Files,
        paired: bool,
        runtime: Arc<Runtime>,
        start: impl FnOnce(&Path) -> Result<Client>,
    ) -> Result<Self> {
        let started = Instant::now();
        let db = files.database();
        let writer = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(db.with_extension("sqlite-writer"))?;
        writer
            .try_lock()
            .context("This profile is already open or unavailable.")?;
        let client = {
            let _guard = runtime.enter();
            start(&db)?
        };
        Ok(Self {
            client,
            files,
            access: protected::Access::Ordinary(Default::default()),
            zen: Default::default(),
            probe: OnceLock::new(),
            started,
            paired,
            _runtime: runtime,
            _writer: writer,
        })
    }
}

#[uniffi::export]
impl Session {
    #[uniffi::constructor]
    pub fn open(directory: String, profile: Option<String>) -> Result<Arc<Self>, LabError> {
        Self::from_path(Path::new(&directory), profile.map(PathBuf::from))
            .map(Arc::new)
            .map_err(|_| LabError::Profile)
    }

    /// Import exactly once. A failed parse, open or rename cannot replace a
    /// working profile. Local-only edits stay in their original database.
    #[uniffi::constructor]
    pub fn import_profile(directory: String, data: Vec<u8>) -> Result<Arc<Self>, LabError> {
        let data = zeroize::Zeroizing::new(data);
        let incoming = || -> Result<Self> {
            ensure!(data.len() < 16 * 1024, "Invalid profile size.");
            let dir = Path::new(&directory);
            private_directory(dir)?;
            let target = dir.join("paired.mellow.json");
            ensure!(!target.try_exists()?, "Already paired.");
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            temp.write_all(&data)?;
            temp.as_file().sync_all()?;
            let mut client = Self::from_path(dir, Some(temp.path().to_path_buf()))?;
            temp.persist_noclobber(&target)?;
            client.files.source = target;
            Ok(client)
        };
        incoming().map(Arc::new).map_err(|_| LabError::Profile)
    }

    /// Only builds explicitly made for a test offer network enrollment.
    pub fn has_trial(&self) -> bool {
        !self.is_protected() && !self.paired && option_env!("MELLOW_TRIAL").is_some()
    }

    /// The local profile's UUID survives a dropped enrollment response.
    /// Use the same no-clobber import as the file picker.
    pub fn join_trial(&self) -> Result<Arc<Self>, LabError> {
        let join = || -> Result<Arc<Self>> {
            ensure!(
                self.has_trial() && self.client.snapshot().model.is_some(),
                "This profile cannot join the test."
            );
            let dir = self
                .files
                .directory
                .to_str()
                .context("Invalid data directory.")?;
            let target = option_env!("MELLOW_TRIAL").context("No test configured.")?;
            let installation = read_profile(&self.files.source)?.binding.device;
            let data = self
                ._runtime
                .block_on(mellow_sync::join_trial(target, installation))?;
            Ok(Self::import_profile(dir.to_owned(), data)?)
        };
        join().map_err(|_| LabError::Profile)
    }

    pub fn revision(&self) -> u64 {
        self.client
            .snapshot()
            .changed_at
            .duration_since(self.started)
            .as_nanos() as u64
    }

    pub fn sidebar(&self) -> Sidebar {
        self.workspace(String::new())
    }

    pub fn workspace(&self, space: String) -> Sidebar {
        sidebar::sidebar(
            &self.client.snapshot(),
            self.paired,
            space.parse().unwrap_or(mellow_model::HOME),
        )
    }

    pub fn perform(
        &self,
        action: Action,
        selected: String,
        value: String,
    ) -> Result<String, LabError> {
        let snap = self.client.snapshot();
        let m = snap.model.as_ref().ok_or(LabError::Locked)?;
        let (id, command) = sidebar::build(m, action, &selected, value)?;
        self.client.edit(command).map_err(|_| LabError::Save)?;
        Ok(id.to_string())
    }

    /// Present shared split order without saving local focus or window size.
    pub fn pane_ids(&self, selected: String) -> Result<Vec<String>, LabError> {
        let snap = self.client.snapshot();
        let m = snap.model.as_ref().ok_or(LabError::Locked)?;
        let id = selected.parse().map_err(|_| LabError::Select)?;
        m.tab(id).ok_or(LabError::Tab)?;
        if let Some(grid) = m.grids.values().find(|grid| grid.tree.contains(id)) {
            let mut ids = Vec::new();
            grid.tree.visit(&mut |tab| ids.push(tab.to_string()));
            Ok(ids)
        } else {
            Ok(vec![selected])
        }
    }

    pub fn set_online(&self, online: bool) {
        if self.paired {
            self.client.set_online(online);
            self.set_children_online(online);
        }
    }

    pub fn lock(&self) -> Result<(), LabError> {
        let mut review = self.zen.lock().map_err(|_| LabError::Save)?;
        *review = None;
        if !self.is_protected() {
            self.client.lock().map_err(|_| LabError::Save)?;
        }
        self.lock_protected_spaces()?;
        if let Some(Some(server)) = self.probe.get() {
            server.clear();
        }
        Ok(())
    }

    pub fn unlock(&self) -> Result<(), LabError> {
        if self.is_protected() {
            return Err(LabError::Locked);
        }
        let profile = read_profile(&self.files.source).map_err(|_| LabError::Profile)?;
        let key = Key::decode(&profile.key).map_err(|_| LabError::Profile)?;
        self.client.unlock(key).map_err(|_| LabError::Profile)
    }

    pub fn page(&self, isolated: bool) -> Result<Page, LabError> {
        if self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let (id, url) = self.test_server()?.open(isolated);
        Ok(Page {
            id: id.to_string(),
            url,
        })
    }

    pub fn ubo_check(&self) -> Result<Page, LabError> {
        if self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let (id, url) = self.test_server()?.guarded();
        Ok(Page {
            id: id.to_string(),
            url,
        })
    }

    pub fn evidence(&self, id: String) -> Option<Evidence> {
        self.client.snapshot().model.as_ref()?;
        let counters = self.probe.get()?.as_ref()?.counters(id.parse().ok()?)?;
        Some(Evidence {
            controls: counters.control,
            direct_hits: counters.direct,
            redirect_starts: counters.redirect,
            redirect_hits: counters.redirected,
            ready: counters.ready,
            clicks: counters.clicks,
            leaks: counters.leaks,
            video: counters.video,
            keystrokes: counters.keystrokes,
            stored: counters.stored,
            cosmetic: counters.cosmetic,
            engine_major: counters.engine_major,
        })
    }

    pub fn checkpoint(&self) -> Result<(), LabError> {
        self.client.checkpoint().map_err(|_| LabError::Save)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_import_opens_next_time_and_rejects_concurrent_writers() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("lab");
        let standalone = Session::desktop(&data, None).unwrap();
        assert!(Session::desktop(&data, None).is_err());
        let mut profile = read_profile(&data.join("local.mellow.json")).unwrap();
        profile.binding.device = Id::new_v4();
        profile.token = Key::generate().encode();
        let input = root.path().join("incoming.mellow.json");
        fs::write(&input, serde_json::to_vec(&profile).unwrap()).unwrap();
        let paired = standalone.import_file(&input).unwrap();
        assert!(paired.sidebar().paired);
        assert!(Session::desktop(&data, None).is_err());
        drop(paired);
        fs::remove_file(input).unwrap();
        let reopened = Session::desktop(&data, None).unwrap();
        assert!(reopened.sidebar().paired);
        assert!(standalone.import_file(root.path()).is_err());
    }

    #[test]
    fn mobile_import_keeps_local_edits_and_rejects_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().to_string();
        let destination = dir.path().join("paired.mellow.json");
        let local = Session::from_path(dir.path(), None).unwrap();
        local
            .perform(Action::NewTab, String::new(), String::new())
            .unwrap();
        let unpaired = fs::read(dir.path().join("local.mellow.json")).unwrap();
        for input in [vec![0; 16384], b"invalid".to_vec(), unpaired] {
            assert!(Session::import_profile(home.clone(), input).is_err());
            assert!(!destination.exists());
        }
        let mut profile = read_profile(&dir.path().join("local.mellow.json")).unwrap();
        profile.binding.device = Id::new_v4();
        profile.token = Key::generate().encode();
        let sample = serde_json::to_vec(&profile).unwrap();
        let paired = Session::import_profile(home.clone(), sample.clone()).unwrap();
        paired.lock().unwrap();
        paired.unlock().unwrap();
        assert!(paired.sidebar().paired && paired.sidebar().rows.is_empty());
        assert_eq!(local.sidebar().rows.len(), 1);
        assert!(Session::import_profile(home, sample.clone()).is_err());
        assert_eq!(fs::read(destination).unwrap(), sample);
    }

    #[test]
    fn reopening_a_closed_test_page_assigns_a_fresh_identity() {
        let home = tempfile::tempdir().unwrap();
        let session = Session::from_path(home.path(), None).unwrap();
        let open = || {
            session
                .perform(Action::NewTab, String::new(), "Work".into())
                .unwrap()
        };
        let id = open();
        session
            .perform(Action::Close, id.clone(), String::new())
            .unwrap();
        let replacement = open();
        assert_ne!(replacement, id);
        assert!(session.pane_ids(id).is_err());
        let rows = session.sidebar().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Work");
        assert_eq!(rows[0].id, replacement);
    }

    #[test]
    fn native_shell_edits_reopen_and_locked_sessions_forget_active_pages() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::from_path(dir.path(), None).unwrap();
        let folder = s.perform(Action::NewFolder, "".into(), "".into()).unwrap();
        let tab = s.perform(Action::NewTab, "".into(), "".into()).unwrap();
        s.perform(Action::Nest, tab.clone(), "".into()).unwrap();
        s.perform(Action::Rename, tab.clone(), "One".into())
            .unwrap();
        s.perform(Action::GlobalEngine, "".into(), "".into())
            .unwrap();
        assert_eq!(s.sidebar().rows[1].depth, 1);
        assert_eq!(s.sidebar().rows[1].requested, "Chromium");
        let other = s.perform(Action::NewTab, "".into(), "".into()).unwrap();
        s.perform(Action::Split, tab.clone(), "".into()).unwrap();
        assert_eq!(
            s.pane_ids(other.clone()).unwrap(),
            [tab.clone(), other.clone()]
        );
        let first = &s.sidebar().rows[1];
        assert_eq!(first.pane_index, 0);
        s.perform(Action::Swap, tab.clone(), "".into()).unwrap();
        assert_eq!(s.pane_ids(other.clone()).unwrap(), [other, tab.clone()]);
        let swapped = &s.sidebar().rows[1];
        assert_eq!(swapped.pane_index, 1);
        assert_eq!(first.grid_id, swapped.grid_id);
        assert_eq!(first.navigation_id, swapped.navigation_id);
        s.perform(Action::Navigate, tab.clone(), "".into()).unwrap();
        assert_ne!(swapped.navigation_id, s.sidebar().rows[1].navigation_id);
        s.perform(Action::SpaceEngine, String::new(), String::new())
            .unwrap();
        s.perform(Action::SpaceEngine, String::new(), String::new())
            .unwrap();
        assert_eq!(s.sidebar().rows[1].requested, "Gecko");
        s.perform(Action::TabEngine, tab.clone(), "Chromium".into())
            .unwrap();
        assert_eq!(s.sidebar().rows[1].requested, "Chromium");
        s.perform(Action::TabEngine, tab.clone(), "Inherit".into())
            .unwrap();
        assert_eq!(s.sidebar().rows[1].requested, "Gecko");
        assert_eq!(s.sidebar().rows.iter().filter(|r| r.split).count(), 2);
        assert!(s.probe.get().is_none());
        let page = s.page(false).unwrap();
        assert!(s.probe.get().is_some());
        assert!(s.evidence(page.id.clone()).is_some());
        let edit = s.sidebar().trace;
        assert_eq!(edit.len(), 6);
        s.lock().unwrap();
        assert!(s.sidebar().trace.is_empty());
        assert!(s.sidebar().rows.is_empty());
        assert!(s.page(false).is_err());
        assert!(s.pane_ids(tab).is_err());
        assert!(s.ubo_check().is_err());
        assert!(
            s.perform(Action::Close, folder.clone(), String::new())
                .is_err()
        );
        s.unlock().unwrap();
        assert_eq!(s.sidebar().trace, edit);
        assert!(s.evidence(page.id).is_none());
        s.perform(Action::Close, folder, "".into()).unwrap();
        let last = s.sidebar().trace;
        s.checkpoint().unwrap();
        drop(s);
        let s = Session::from_path(dir.path(), None).unwrap();
        assert_eq!(s.sidebar().trace, last);
        let view = s.sidebar();
        assert_eq!(view.rows.len(), 2);
        assert!(view.rows.iter().any(|r| r.title == "One" && r.recovered));
    }
}
