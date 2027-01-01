//! Native shells share the model and its durable edits. Only the local UI can open
//! a page. Updating the sidebar never starts an engine or fetches a remote URL.
mod comparison;
pub use comparison::{
    ComparisonAction, ComparisonBatch, ComparisonInput, ComparisonPause, ComparisonPoint,
    ComparisonStep, FrameBand, PixelCounts, compare_pixels,
};
mod dialog;
pub mod document;
pub use dialog::{DialogText, page_dialog, valid_page_reply};
mod enrollment;
pub use enrollment::{DeviceLink, LinkCommand, LinkStep, SyncDevice};
mod frame_check;
#[cfg(feature = "apple-webkit")]
mod webkit;
#[cfg(feature = "apple-webkit")]
pub use webkit::{webkit_cosmetic_style, webkit_filter_id, webkit_request_rules};
mod health;
mod history;
pub use frame_check::{SidebarCheck, SidebarMark};
pub use history::{HistoryPage, HistoryVisit};
mod icons;
mod import;
mod local_copy;
pub use local_copy::{LocalGroup, LocalIndex, LocalItem, LocalReview};
mod profile;
mod protected;
pub use icons::SiteIcon;
pub use import::{ZenPin, ZenReport, ZenSource, zen_file_limit};
mod sites;
pub use sites::{MobileSiteStorage, SiteStorage};
mod storage;
mod upload;
pub use profile::opening;
use profile::private_directory;
#[cfg(test)]
use profile::read_profile;
pub use protected::{AddressMove, IsolatedEntry, ProtectedEntry, SpaceChoice, SpaceKind};
pub use storage::DeviceStorage;
pub use upload::{UploadPolicy, upload_policy, valid_upload_name};
mod close_selection;
mod conflicts;
pub use conflicts::EditReview;
mod local;
pub use close_selection::CloseReview;
#[cfg(test)]
mod peers;
pub use local::{Preferences, Recent, SavedTab};
mod form_check;
pub use form_check::FormStatus;
mod passwords;
pub use passwords::*;
mod filters;
pub use filters::*;
mod filter_check;
pub use filter_check::{FilterOutcome, FilterReport};
mod layout;
pub use layout::{Layout, PanePair, Region, SplitEdge, split_edge};
mod organize;
pub use organize::{DropTarget, RenameTicket, TabMatch, TabPick};
mod navigation;
pub use navigation::{
    Address, DownloadDetails, PreparedNewTab, Visit, address, blocked_request, download_details,
    filter_domains, same_web_origin, search_engines, site_origin, web_address,
};
mod sidebar;
pub use sidebar::{
    Action, Row, Sidebar, SpaceInfo,
    patch::{RowRun, SidebarPatch},
};

use anyhow::Result;
use mellow_model::Id;
use mellow_probe::Probe;
use mellow_sync::{Binding, Client, Key, Profile};
use mellow_wire::Stream;
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

/// Shared by the native shells, including source kits built without Git.
#[uniffi::export]
pub fn build_label() -> String {
    mellow_version::LABEL.into()
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum LabError {
    #[error("Could not open this test profile.")]
    Profile,
    #[error(
        "A newer version of Mellow Next saved this data. Update Mellow Next on this device to open it."
    )]
    NeedsUpdate,
    #[error("Select a tab or folder.")]
    Select,
    #[error("Select a tab.")]
    Tab,
    #[error("Add a second tab to create a split.")]
    Pair,
    #[error("Move Essentials into this Space before splitting them.")]
    TileSplit,
    #[error("Remove the tabs from their current split first.")]
    ExistingSplit,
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
    #[error(
        "Couldn’t open local tabs. Close any other window using the local profile and try again."
    )]
    LocalProfile,
    #[error("The local or synced sidebar changed. Review the tabs again.")]
    LocalChanged,
    #[error("Couldn’t copy the local tabs. Neither sidebar changed.")]
    LocalSave,
    #[error("Choose a copy of zen-sessions.jsonlz4 or a Zen session backup.")]
    ZenFormat,
    #[error("{0}")]
    ZenFiles(mellow_zen::Error),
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
    #[error("Check the code. Copy the whole setup code, link code or recovery code.")]
    LinkInvalid,
    #[error("A link request is already in progress. Finish it or wait for it to expire.")]
    LinkBusy,
    #[error("This code expired or was cancelled. Start again with a new code.")]
    LinkClosed,
    #[error("Couldn’t reach the relay. Check the address and connection, then try again.")]
    LinkOffline,
    #[error("Those digits don’t match. Check the new device and try again.")]
    LinkMismatch,
    #[error("The link request changed. Open Sync again.")]
    LinkChanged,
    #[error("Use the server key change code for the server ID shown on this device.")]
    ServerCode,
    #[error(
        "The relay couldn’t verify this device’s sync history. The server address and key are unchanged."
    )]
    ServerHistory,
    #[error("This device no longer has access to personal sync.")]
    DeviceAccess,
    #[error("The device list changed. Refresh it before trying again.")]
    DeviceChanged,
    #[error(
        "Open Mellow Next on each remaining device so it can receive new keys, then try again."
    )]
    DeviceMissing,
    #[error("Couldn’t verify the device keys. Check the relay before trying again.")]
    DeviceInvalid,
    #[error("This relay has reached its key change limit. Set up a new relay to continue.")]
    DeviceFull,
    #[error(
        "Remove the old recovery code or another entry in Linked devices before creating another recovery code."
    )]
    RecoveryExists,
    #[error("This recovery code is invalid, was removed or has already been used.")]
    RecoveryClosed,
    #[error("The name changed. Review the current name and try again.")]
    NameChanged,
    #[error("The blocker couldn’t load its rules.")]
    Filters,
    #[error("Change this in an ordinary Space. It applies to every Space.")]
    FilterScope,
    #[error("Your rules are longer than 48 KB. Remove some lines and save again.")]
    RulesTooLong,
    #[error("There are too many rules and sites. Remove some of them first.")]
    FiltersTooLarge,
    #[error("You can set blocking for up to 2,000 sites. Remove one first.")]
    TooManySites,
    #[error("You can add up to 64 lists of your own. Remove one first.")]
    TooManyLists,
    #[error("This list is already added.")]
    ListExists,
    #[error("Enter the address of a list. It must start with https://.")]
    ListAddress,
    #[error("This list is no longer available.")]
    FilterList,
    #[error("{0}")]
    ListPreview(String),
}

#[derive(uniffi::Record)]
pub struct Page {
    pub id: String,
    pub url: String,
}

impl From<(Id, String)> for Page {
    fn from((id, url): (Id, String)) -> Self {
        Self {
            id: id.to_string(),
            url,
        }
    }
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
    pub fresh: u32,
    pub restored: u32,
    pub reused_tab: u32,
    pub reused_session: u32,
    pub storage_details: String,
    pub cosmetic: u32,
    pub engine_major: u32,
}

#[derive(uniffi::Object)]
pub struct Session {
    client: Arc<Client>,
    vault: Option<std::sync::Weak<Client>>,
    // The directory owns its children. A transfer between siblings must
    // neither keep the parent alive nor create a reference cycle.
    siblings: std::sync::Weak<std::sync::Mutex<protected::Directory>>,
    moving: std::sync::Mutex<()>,
    enrolling: std::sync::Mutex<Option<enrollment::ServerPrompt>>,
    files: Files,
    fresh_on_device: bool,
    password_device: Option<Arc<passwords::Device>>,
    access: protected::Access,
    zen: std::sync::Mutex<Option<import::Draft>>,
    sidebar_index: std::sync::Mutex<sidebar::patch::Index>,
    renames: organize::Renames,
    local_copy: std::sync::Mutex<Option<local_copy::Draft>>,
    // The rules as a screen last received them, and the policies in use by
    // a phone. Both hold private text, so locking this Space drops them.
    rules_shown: std::sync::Mutex<Option<String>>,
    page_rules: std::sync::Mutex<filters::PageRules>,
    inherited_filters: std::sync::Mutex<Option<(Instant, u64)>>,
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
    // New Windows child stores can use a short path below the browser
    // profile while the child journal remains in its original directory.
    site_root: Option<PathBuf>,
    source: PathBuf,
    storage: storage::Storage,
    binding: Binding,
}

impl Files {
    fn database(&self) -> PathBuf {
        self.directory
            .join(format!("{}.sqlite", self.binding.device))
    }
}

impl Session {
    /// Subscribe before inspecting the sidebar. A change between the read and
    /// the first poll of the returned future must still wake the window.
    pub fn sidebar_changed(&self) -> impl std::future::Future<Output = ()> + Send + use<> {
        let mut updates = self.client.subscribe();
        async move {
            let _ = updates.changed().await;
        }
    }

    /// A pane that was hidden when a peer navigated can return in the
    /// middle of a later replay. Wait for the settled sidebar before loading.
    pub fn can_resume_following(&self) -> bool {
        let snapshot = self.visible_snapshot();
        snapshot.model.is_some() && !snapshot.replaying
    }

    /// A snapshot-only check for desktop paint while its writer is busy.
    pub fn is_locked(&self) -> bool {
        self.visible_snapshot().model.is_none()
    }

    // Check access before taking a review or storage lock. Expiry itself
    // clears open reviews and locks the local store.
    fn visible_snapshot(&self) -> Arc<mellow_sync::Snapshot> {
        self.snapshot_for_access(!self.is_protected() || self.protected_active())
    }

    fn snapshot_for_access(&self, allowed: bool) -> Arc<mellow_sync::Snapshot> {
        if !allowed {
            let mut hidden = self.client.snapshot();
            // The grant is authoritative even if publishing the lock failed.
            if hidden.model.is_some() {
                Arc::make_mut(&mut hidden).model = None;
            }
            return hidden;
        }
        self.client.snapshot()
    }

    fn require_unlocked(&self) -> Result<(), LabError> {
        self.visible_snapshot()
            .model
            .as_ref()
            .map(|_| ())
            .ok_or(LabError::Locked)
    }

    fn inherited_engine(&self) -> Option<mellow_model::Engine> {
        self.vault
            .as_ref()?
            .upgrade()?
            .snapshot()
            .model
            .as_ref()?
            .global
            .value
    }

    fn test_server(&self) -> Result<&Probe, LabError> {
        self.test_server_at(0)
    }

    fn test_server_at(&self, port: u16) -> Result<&Probe, LabError> {
        if self.is_isolated() || self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        self.probe
            .get_or_init(|| self._runtime.block_on(Probe::start_at(port)).ok())
            .as_ref()
            .filter(|server| port == 0 || port == server.port())
            .ok_or(LabError::Profile)
    }
}

#[uniffi::export]
impl Session {
    pub fn revision(&self) -> u64 {
        use mellow_model::Engine;
        let snapshot = self.client.snapshot();
        let change = snapshot.changed_at.duration_since(self.started).as_nanos() as u64;
        if self.vault.is_none() || snapshot.model.is_none() {
            return change;
        }
        // A change token, not a cursor. Invalidate the child only on a
        // change to this preference, never on unrelated vault activity.
        let engine = match self.inherited_engine() {
            None => 0,
            Some(Engine::Gecko) => 1,
            Some(Engine::Chromium) => 2,
            Some(Engine::WebKit) => 3,
            Some(Engine::Ladybird) => 4,
        };
        ((change << 3) | engine) ^ self.inherited_filters()
    }

    pub fn sidebar(&self) -> Sidebar {
        self.workspace(String::new())
    }

    pub fn workspace(&self, space: String) -> Sidebar {
        let selected = space.parse().unwrap_or(mellow_model::HOME);
        let snap = self.visible_snapshot();
        if self.vault.is_some() {
            sidebar::with_default(&snap, self.paired, selected, self.inherited_engine())
        } else {
            sidebar::sidebar(&snap, self.paired, selected)
        }
    }

    pub fn perform(
        &self,
        action: Action,
        selected: String,
        value: String,
    ) -> Result<String, LabError> {
        let snap = self.visible_snapshot();
        let m = snap.model.as_ref().ok_or(LabError::Locked)?;
        // A global setting is always written to the ordinary stream. Pass
        // neither the selected tab nor the private Space identifier to it.
        if matches!(action, Action::GlobalEngine)
            && let Some(parent) = &self.vault
        {
            let client = parent.upgrade().ok_or(LabError::Locked)?;
            let parent = client.snapshot();
            let global = parent.model.as_ref().ok_or(LabError::Locked)?;
            let (id, command) = sidebar::build(global, action, "", value)?;
            client.edit(command).map_err(|_| LabError::Save)?;
            return Ok(id.to_string());
        }
        let (id, command) = sidebar::build(m, action, &selected, value)?;
        if matches!(action, Action::Close) && m.tab(id).is_some() {
            self.close_at(selected, None)?;
        } else {
            self.client.edit(command).map_err(|_| LabError::Save)?;
        }
        Ok(id.to_string())
    }

    /// Present shared split order without saving local focus or window size.
    pub fn pane_ids(&self, selected: String) -> Result<Vec<String>, LabError> {
        let snap = self.visible_snapshot();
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

    /// Sync waits because another device uses a newer version. Everything
    /// saved here stays available, and nothing is lost by waiting.
    pub fn needs_update(&self) -> bool {
        use mellow_sync::Connection::Paused;
        let snapshot = self.client.snapshot();
        snapshot.held == Some(mellow_wire::Stop::Unsupported)
            || snapshot.connection == Paused(mellow_wire::Stop::Unsupported)
    }

    pub fn set_online(&self, online: bool) {
        self.for_each_stream(|client| client.set_online(online));
    }

    pub fn network_changed(&self) {
        self.for_each_stream(Client::network_changed);
    }

    pub fn resume_sync(&self) {
        self.for_each_stream(Client::resume_sync);
    }

    pub fn lock(&self) -> Result<(), LabError> {
        if !self.is_protected() {
            self.lock_client()?;
        }
        self.revoke_access(true)?;
        if let Some(Some(server)) = self.probe.get() {
            server.clear();
        }
        Ok(())
    }

    pub fn page(&self, isolated: bool) -> Result<Page, LabError> {
        Ok(self.test_server()?.open(isolated).into())
    }

    pub fn linked_page(&self) -> Result<Page, LabError> {
        Ok(self.test_server()?.linked().into())
    }

    pub fn storage_page(&self, slot: u8) -> Result<Page, LabError> {
        Ok(self.test_server()?.storage(slot).into())
    }

    /// Only the standalone test session can reuse a previous loopback origin.
    /// The OS chooses a free port on the first launch.
    pub fn restart_page(&self, slot: u8, port: u16) -> Result<Page, LabError> {
        if self.paired || !matches!(self.files.storage, storage::Storage::Test) {
            return Err(LabError::Locked);
        }
        Ok(self.test_server_at(port)?.saved_storage(slot).into())
    }

    pub fn ubo_check(&self) -> Result<Page, LabError> {
        Ok(self.test_server()?.guarded().into())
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
            fresh: counters.fresh,
            restored: counters.restored,
            reused_tab: counters.reused_tab,
            reused_session: counters.reused_session,
            storage_details: counters.storage_details(),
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
    // Windows refuses even an EOF read on a file with an exclusive writer
    // lock. Check the lease is actually empty, and scan every data file.
    pub(crate) fn profile_bytes(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
        if path.extension().is_some_and(|ext| ext == "sqlite-writer")
            || path.ends_with("blocking/lock")
        {
            assert_eq!(path.metadata()?.len(), 0);
            return Ok(Vec::new());
        }
        std::fs::read(path)
    }

    use super::*;
    #[test]
    fn privacy_scan_verifies_the_live_filter_lease_is_empty() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("blocking");
        std::fs::create_dir(&dir).unwrap();
        let lease = dir.join("lock");
        let file = std::fs::File::create(&lease).unwrap();
        file.try_lock().unwrap();
        assert!(profile_bytes(&lease).unwrap().is_empty());
        drop(file);
        std::fs::write(&lease, b"unexpected").unwrap();
        assert!(std::panic::catch_unwind(|| profile_bytes(&lease)).is_err());
        let ordinary = home.path().join("lock");
        std::fs::write(&ordinary, b"marker").unwrap();
        assert_eq!(profile_bytes(&ordinary).unwrap(), b"marker");
    }

    #[test]
    fn restart_check_requires_the_same_local_origin_in_a_disposable_session() {
        let home = tempfile::tempdir().unwrap();
        let launch = || Session::open(home.path().to_str().unwrap().into(), None).unwrap();
        let first = launch();
        let page = first.restart_page(2, 0).unwrap();
        let port = first.test_server().unwrap().port();
        assert!(page.url.starts_with(&format!("http://127.0.0.1:{port}/")));
        assert!(page.url.ends_with("/saved-2"));
        assert!(first.restart_page(0, 1000).is_err());
        let child = first.create_isolated("Journal".into()).unwrap();
        assert!(child.restart_page(0, 0).is_err());
        drop(child);
        drop(first);

        let next = launch();
        let resumed = next.restart_page(2, port).unwrap();
        assert_ne!(resumed.id, page.id);
        assert!(next.evidence(page.id).is_none());
        assert_eq!(next.test_server().unwrap().port(), port);
        let other = tempfile::tempdir().unwrap();
        let device = Arc::new(crate::storage::tests::MemoryStore::default());
        let browser = Session::managed(other.path(), device).unwrap();
        assert!(browser.restart_page(0, 0).is_err());
    }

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
    fn sidebar_wakes_for_an_edit_before_the_window_starts_waiting() {
        let home = tempfile::tempdir().unwrap();
        let session = Session::from_path(home.path(), None).unwrap();
        let change = session.sidebar_changed();
        assert!(session.sidebar().rows.is_empty());
        session
            .perform(Action::NewTab, String::new(), "Work".into())
            .unwrap();
        session._runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(1), change)
                .await
                .unwrap();
        });
        assert_eq!(session.sidebar().rows.len(), 1);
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
        let linked = s.linked_page().unwrap();
        assert_ne!(linked.id, page.id);
        assert!(linked.url.ends_with("/linked"));
        let sample = s.storage_page(2).unwrap();
        assert_ne!(sample.id, page.id);
        assert!(sample.url.ends_with("/store-2"));
        let edit = s.sidebar().trace;
        assert_eq!(edit.len(), 6);
        s.lock().unwrap();
        assert!(s.sidebar().trace.is_empty());
        assert!(s.sidebar().rows.is_empty());
        assert!(s.page(false).is_err());
        assert!(s.storage_page(2).is_err());
        assert!(s.linked_page().is_err());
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
