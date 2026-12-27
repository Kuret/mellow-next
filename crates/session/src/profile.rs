//! Session startup and the one-time transfer of a device credential.
use crate::{Binding, Client, Files, Id, Key, LabError, Profile, Session, Stream, protected};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::runtime::{Builder, Runtime};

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

pub(super) fn read_profile(path: &Path) -> Result<Profile> {
    Ok(serde_json::from_slice(&profile_bytes(path)?)?)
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

    pub fn unlock(&self) -> Result<(), LabError> {
        if self.is_protected() {
            return Err(LabError::Locked);
        }
        let profile = read_profile(&self.files.source).map_err(|_| LabError::Profile)?;
        let key = Key::decode(&profile.key).map_err(|_| LabError::Profile)?;
        self.client.unlock(key).map_err(|_| LabError::Profile)
    }
}
