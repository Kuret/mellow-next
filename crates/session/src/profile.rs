//! Session startup and the one-time transfer of a device credential.
mod choice;
mod offline;
use crate::{Binding, Client, Files, Id, Key, LabError, Profile, Session, Stream, protected};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::runtime::{Builder, Runtime};

use crate::{
    DeviceStorage,
    storage::{self, Storage},
};
use zeroize::Zeroizing;

pub(super) const PAIRED: &str = "paired.mellow.json";
const LOCAL: &str = "local.mellow.json";

fn local_profile() -> Profile {
    Profile {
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
    }
}

#[cfg(test)]
pub(super) fn read_profile(path: &Path) -> Result<Profile> {
    storage::parse(&storage::incoming(path)?)
}

/// Why a profile did not open, for the person who has to act on it.
pub fn opening(error: anyhow::Error) -> LabError {
    if error.is::<mellow_sync::NeedsUpdate>() {
        LabError::NeedsUpdate
    } else {
        LabError::Profile
    }
}

pub(super) fn private_directory(dir: &Path) -> Result<()> {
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
    pub fn desktop(dir: &Path, explicit: Option<PathBuf>) -> Result<Self> {
        if let Some(source) = explicit {
            return Self::from_path(dir, Some(source));
        }
        Self::saved(dir, Storage::Test)
    }

    /// The installed browser always supplies a device store. A legacy app
    /// profile is upgraded only after validating its key against the database.
    pub fn managed(dir: &Path, vault: Arc<dyn DeviceStorage>) -> Result<Self> {
        Self::saved(dir, Storage::Device(vault))
    }

    pub fn system_browser(dir: &Path) -> Result<Self> {
        Self::managed(dir, storage::system()?)
    }

    fn saved(dir: &Path, storage: Storage) -> Result<Self> {
        let source = choice::selected(dir, &storage)?.then(|| dir.join(PAIRED));
        Self::load(dir, source, storage)
    }

    pub fn import_file(&self, path: &Path) -> Result<Arc<Self>> {
        let mut bytes = storage::incoming(path)?;
        Ok(self.pair_profile(std::mem::take(&mut *bytes))?)
    }

    pub fn from_path(dir: &Path, source: Option<PathBuf>) -> Result<Self> {
        Self::load(dir, source, Storage::Test)
    }

    fn load(dir: &Path, source: Option<PathBuf>, storage: Storage) -> Result<Self> {
        private_directory(dir)?;
        let paired = source.is_some();
        let source = source.unwrap_or_else(|| dir.join(LOCAL));
        if !paired && !source.try_exists()? {
            storage.save(&source, false, &local_profile(), None)?;
        }
        let loaded = storage.load(&source, paired, true)?;
        let session = Self::prepare(dir, source, storage, paired, &loaded.profile, None)?;
        let mut hint_key = loaded.hint_key;
        if let Some(original) = loaded.original {
            hint_key = session.files.storage.save(
                &session.files.source,
                paired,
                &loaded.profile,
                Some(&original),
            )?;
        }
        // Paired installs from early builds may also retain an independent
        // local profile. Migrate it without joining either database.
        if paired && session.files.storage.legacy_local(&dir.join(LOCAL)) {
            Self::load(dir, None, session.files.storage.clone())?;
        }
        session.load_password_device(hint_key);
        session.watch_password_hints();
        session.set_online(paired);
        Ok(session)
    }

    fn import(dir: &Path, storage: Storage, data: Zeroizing<Vec<u8>>) -> Result<Self> {
        Self::install(dir, storage, &storage::parse(&data)?, None)
    }

    pub(super) fn install(
        dir: &Path,
        storage: Storage,
        profile: &Profile,
        grant: Option<&mellow_sync::devices::KeyHistory>,
    ) -> Result<Self> {
        private_directory(dir)?;
        let target = dir.join(PAIRED);
        ensure!(!target.try_exists()?, "This profile is already paired.");
        let session = Self::prepare(dir, target, storage, true, profile, grant)?;
        let hint_key = session
            .files
            .storage
            .save(&session.files.source, true, profile, None)?;
        session.load_password_device(hint_key);
        session.watch_password_hints();
        session.set_online(true);
        Ok(session)
    }

    pub(super) fn device_profile(&self) -> Result<Profile> {
        Ok(self.load_device()?.profile)
    }

    fn load_device(&self) -> Result<storage::Loaded> {
        ensure!(!self.is_isolated(), "Choose an ordinary profile.");
        let mut loaded = self
            .files
            .storage
            .load(&self.files.source, self.paired, false)?;
        ensure!(
            loaded.profile.binding == self.files.binding,
            "The device profile changed."
        );
        self.client.resolve_device_profile(&mut loaded.profile)?;
        Ok(loaded)
    }

    fn prepare(
        dir: &Path,
        source: PathBuf,
        storage: Storage,
        paired: bool,
        profile: &Profile,
        grant: Option<&mellow_sync::devices::KeyHistory>,
    ) -> Result<Self> {
        let b = profile.binding;
        let token_valid = if paired {
            mellow_wire::link::Transport::parse(&profile.endpoint)
                .and_then(|mode| mode.credential(&profile.token))
                .is_some()
        } else {
            profile.token.is_empty()
        };
        ensure!(
            ![b.device, b.stream.scope, b.stream.epoch, b.stream.server]
                .iter()
                .any(Id::is_nil)
                && token_valid,
            "Invalid device profile."
        );
        let files = Files {
            directory: dir.to_owned(),
            site_root: None,
            source,
            binding: b,
            storage,
        };
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("mellow-network")
            .build()?;
        // Never send a credential or upload edits until its file is durable.
        let session = Self::with_client(files, paired, Arc::new(runtime), |db| {
            Client::start_borrowed(db, profile, false)
        })?;
        if paired {
            session.prepare_personal(profile, grant)?;
            let _guard = session._runtime.enter();
            session.client.enable_visit_sync(profile)?;
        }
        session.resume_children(&profile.credential());
        Ok(session)
    }

    pub(super) fn with_client(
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
        // A missing preference on a pre-existing journal means that the
        // earlier browser kept temporary sessions. Preserve that choice.
        let fresh_on_device = matches!(files.storage, Storage::Device(_)) && !db.try_exists()?;
        let client = {
            let _guard = runtime.enter();
            start(&db)?
        };
        Ok(Self {
            client: Arc::new(client),
            vault: None,
            siblings: Default::default(),
            moving: Default::default(),
            enrolling: Default::default(),
            password_device: crate::passwords::Device::for_files(&files),
            files,
            fresh_on_device,
            access: protected::Access::Ordinary(Default::default()),
            zen: Default::default(),
            sidebar_index: Default::default(),
            renames: Default::default(),
            local_copy: Default::default(),
            rules_shown: Default::default(),
            page_rules: Default::default(),
            inherited_filters: Default::default(),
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
            .map_err(opening)
    }

    #[uniffi::constructor]
    pub fn open_browser(
        directory: String,
        storage: Option<Box<dyn DeviceStorage>>,
    ) -> Result<Arc<Self>, LabError> {
        let dir = Path::new(&directory);
        match storage {
            Some(vault) => Self::managed(dir, Arc::from(vault)),
            None => Self::system_browser(dir),
        }
        .map(Arc::new)
        .map_err(opening)
    }

    /// The standalone lab retains its original plain test-file format.
    #[uniffi::constructor]
    pub fn import_profile(directory: String, data: Vec<u8>) -> Result<Arc<Self>, LabError> {
        Self::import(Path::new(&directory), Storage::Test, Zeroizing::new(data))
            .map(Arc::new)
            .map_err(|_| LabError::Profile)
    }

    /// An installed browser pairs exactly once, through its current store.
    pub fn pair_profile(&self, data: Vec<u8>) -> Result<Arc<Self>, LabError> {
        let data = Zeroizing::new(data);
        if self.is_isolated() || self.paired || self.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        let _guard = self.enrolling.try_lock().map_err(|_| LabError::LinkBusy)?;
        if self.has_pending_link()? {
            return Err(LabError::LinkBusy);
        }
        let next = Self::import(&self.files.directory, self.files.storage.clone(), data)
            .map_err(|_| LabError::Profile)?;
        self.client.invalidate_prepared_edits();
        Ok(Arc::new(next))
    }

    /// Only builds explicitly made for a test offer network enrollment.
    pub fn has_trial(&self) -> bool {
        !self.is_isolated()
            && !self.paired
            && option_env!("MELLOW_TRIAL").is_some()
            && self
                .files
                .directory
                .join(PAIRED)
                .try_exists()
                .is_ok_and(|exists| !exists)
    }

    /// The local profile's UUID survives a dropped enrollment response.
    /// Use the same no-clobber import as the file picker.
    pub fn join_trial(&self) -> Result<Arc<Self>, LabError> {
        let join = || -> Result<Arc<Self>> {
            ensure!(
                self.has_trial() && self.client.snapshot().model.is_some(),
                "This profile cannot join the test."
            );
            ensure!(
                !self.has_pending_link()?,
                "Finish linking this device first."
            );
            let target = option_env!("MELLOW_TRIAL").context("No test configured.")?;
            let installation = self.device_profile()?.binding.device;
            let data = self
                ._runtime
                .block_on(mellow_sync::join_trial(target, installation))?;
            Ok(self.pair_profile(data)?)
        };
        join().map_err(|_| LabError::Profile)
    }

    pub fn unlock(&self) -> Result<(), LabError> {
        if self.is_isolated() {
            return Err(LabError::Locked);
        }
        let loaded = self.load_device().map_err(|_| LabError::Profile)?;
        let key = Key::decode(&loaded.profile.key).map_err(|_| LabError::Profile)?;
        self.client.unlock(key).map_err(opening)?;
        self.load_password_device(loaded.hint_key);
        Ok(())
    }
}
