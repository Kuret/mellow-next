//! The browser owns a separate folder per opted-in storage partition.
//! The durable record is a random ID, never a path supplied by a tab,
//! imported profile, or network peer.
use anyhow::{Context, Result, ensure};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct Store {
    sites: PathBuf,
    owner: Uuid,
    id: Uuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Chromium,
    ChromiumUblock,
    Gecko,
    WebKit,
    Ladybird,
    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    LadybirdLab,
}

impl Engine {
    fn directory(self) -> &'static str {
        match self {
            Self::Chromium => "chromium",
            Self::ChromiumUblock => "chromium-ubo",
            Self::Gecko => "gecko",
            Self::WebKit => "webkit",
            Self::Ladybird => "ladybird",
            #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
            Self::LadybirdLab => "ladybird-lab",
        }
    }
}

/// A shared generation lock excludes erasure. Each engine also has exactly
/// one writer. Both locks are released by the OS after a browser crash.
pub struct Lease {
    path: PathBuf,
    _writer: File,
    _generation: File,
}
impl Lease {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(unix)]
impl Drop for Lease {
    fn drop(&mut self) {
        // A concurrent fork retains a copy until exec, even with CLOEXEC.
        // Release the writer before permitting erasure of the generation.
        let _ = self._writer.unlock();
        let _ = self._generation.unlock();
    }
}

impl Store {
    pub fn reserve(data: &Path, owner: Uuid) -> Result<Self> {
        let store = Self::recorded(data, owner, Uuid::new_v4())?;
        create_private(&store.sites)?;
        let marker = store.marker();
        let mut file = File::options().create_new(true).write(true).open(&marker)?;
        let mut prepare = || -> Result<()> {
            file.write_all(store.contents().as_bytes())?;
            file.sync_all()?;
            private_builder().create(store.root())?;
            Ok(())
        };
        if let Err(e) = prepare() {
            drop(file);
            let _ = fs::remove_file(marker);
            return Err(e);
        }
        Ok(store)
    }

    pub fn recorded(data: &Path, owner: Uuid, id: Uuid) -> Result<Self> {
        ensure!(!id.is_nil() && !owner.is_nil(), "Invalid site data record.");
        let sites = std::path::absolute(data)?.join("sites");
        Ok(Self { sites, owner, id })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    fn root(&self) -> PathBuf {
        self.sites.join(self.id.simple().to_string())
    }
    fn marker(&self) -> PathBuf {
        self.sites.join(format!("{}.owner", self.id.simple()))
    }
    fn contents(&self) -> String {
        format!("Mellow sites v1\n{}\n{}\n", self.owner, self.id)
    }

    fn lock(&self, exclusive: bool) -> Result<File> {
        ensure!(
            directory(&self.sites)?,
            "The site data directory is missing."
        );
        let marker = self.marker();
        let mut guard = open_control(&marker, false)?;
        if exclusive {
            guard.try_lock()
        } else {
            guard.try_lock_shared()
        }
        .context("Site data is still in use.")?;
        let mut contents = String::new();
        (&mut guard).take(128).read_to_string(&mut contents)?;
        ensure!(
            contents == self.contents(),
            "The site data belongs to another profile."
        );
        Ok(guard)
    }

    pub fn claim(&self, engine: Engine) -> Result<Lease> {
        self.try_claim(engine)?
            .context("This engine profile is already open.")
    }

    /// Only contention with a writer is transient. A failed ownership check,
    /// erase in progress or filesystem error must stop the launch immediately.
    /// No lock is kept by a waiting caller.
    pub fn try_claim(&self, engine: Engine) -> Result<Option<Lease>> {
        let generation = self.lock(false)?;
        let base = self.root();
        ensure!(directory(&base)?, "The saved site data is missing.");
        let name = engine.directory();
        let writer = open_control(&base.join(format!("{name}.lock")), true)?;
        match writer.try_lock() {
            Ok(()) => (),
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let path = base.join(name);
        create_private(&path)?;
        Ok(Some(Lease {
            path,
            _writer: writer,
            _generation: generation,
        }))
    }

    fn apple_marker(&self) -> PathBuf {
        self.sites.join(format!("{}.wkstore", self.id.simple()))
    }

    /// WKWebsiteDataStore keeps its data outside the engine folder. Register
    /// the cleanup obligation before opening the OS store. Its identifier
    /// always comes from the authenticated local generation, never a filename.
    pub fn claim_apple_webkit(&self) -> Result<Lease> {
        let writer = self.claim(Engine::WebKit)?;
        let marker = open_control(&self.apple_marker(), true)?;
        ensure!(marker.metadata()?.len() == 0, "Invalid site data marker.");
        marker.sync_all()?;
        #[cfg(unix)]
        File::open(&self.sites)?.sync_all()?;
        Ok(writer)
    }

    /// The marker lives outside the folder. After a partial recursive delete,
    /// the device journal can safely retry exactly the same generation.
    pub fn erase(&self) -> Result<()> {
        self.erase_with_apple_webkit(|_| {
            anyhow::bail!("Open a Mac build with WebKit to clear this site data.")
        })
    }

    /// Keep the generation locked through OS removal. A callback must also
    /// succeed if the OS already removed the store before an interruption.
    pub fn erase_with_apple_webkit(&self, remove: impl FnOnce(Uuid) -> Result<()>) -> Result<()> {
        if !directory(&self.sites)? {
            return Ok(());
        }
        let root = self.root();
        if !directory(&root)?
            && !self.marker().try_exists()?
            && !self.apple_marker().try_exists()?
        {
            return Ok(());
        }
        let guard = self.lock(true)?;
        let apple = self.apple_marker();
        match fs::symlink_metadata(&apple) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            result => {
                let info = result?;
                ensure!(
                    info.is_file() && plain(&info) && info.len() == 0,
                    "Invalid site data marker."
                );
                remove(self.id)?;
                fs::remove_file(apple)?;
            }
        }
        if directory(&root)? {
            fs::remove_dir_all(&root)?;
        }
        drop(guard);
        fs::remove_file(self.marker())?;
        Ok(())
    }
}

fn private_builder() -> fs::DirBuilder {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(not(unix))]
    {
        fs::DirBuilder::new()
    }
}

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }
    #[cfg(not(windows))]
    {
        !meta.is_symlink()
    }
}

fn directory(path: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    ensure!(
        meta.is_dir() && plain(&meta),
        "Invalid site data directory."
    );
    Ok(true)
}

fn create_private(path: &Path) -> Result<()> {
    match private_builder().create(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists && directory(path)? => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn open_control(path: &Path, create: bool) -> Result<File> {
    if create {
        match File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(path)
        {
            Ok(file) => return Ok(file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_file() && plain(&meta), "Invalid site data marker.");
    Ok(File::options().read(true).write(true).open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn another_helper_spawning_cannot_prolong_a_closed_profile() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let tab = store.claim(Engine::Ladybird)?;
        // Between fork and exec another helper holds copies of all open
        // descriptors, including both locks. dup shares the same descriptions.
        let inherited = (tab._writer.try_clone()?, tab._generation.try_clone()?);
        assert!(store.erase().is_err());
        drop(tab);
        let next = store.claim(Engine::Ladybird)?;
        assert!(store.erase().is_err());
        drop(next);
        store.erase()?;
        drop(inherited);
        Ok(())
    }

    #[test]
    fn apple_store_removal_holds_the_generation_until_the_os_confirms() -> Result<()> {
        let root = tempfile::tempdir()?;
        let owner = Uuid::new_v4();
        let store = Store::reserve(root.path(), owner)?;
        let other = Store::reserve(root.path(), owner)?;
        let active = store.claim_apple_webkit()?;
        let sibling = other.claim_apple_webkit()?;
        assert!(store.claim_apple_webkit().is_err());
        assert!(
            store
                .erase_with_apple_webkit(|_| panic!("still open"))
                .is_err()
        );
        drop(active);
        assert!(store.erase().is_err());
        let wrong = Store::recorded(root.path(), Uuid::new_v4(), store.id())?;
        assert!(
            wrong
                .erase_with_apple_webkit(|_| panic!("wrong owner"))
                .is_err()
        );
        assert!(
            store
                .erase_with_apple_webkit(|id| {
                    assert_eq!(id, store.id());
                    assert!(store.claim(Engine::Chromium).is_err());
                    anyhow::bail!("OS store is busy")
                })
                .is_err()
        );
        assert!(store.apple_marker().exists() && store.marker().exists());
        fs::remove_dir_all(store.root())?;
        let resumed = Store::recorded(root.path(), owner, store.id())?;
        let mut removed = None;
        resumed.erase_with_apple_webkit(|id| {
            removed = Some(id);
            Ok(())
        })?;
        assert_eq!(removed, Some(store.id()));
        assert!(!store.apple_marker().exists() && !store.marker().exists());
        resumed.erase_with_apple_webkit(|_| panic!("already gone"))?;
        assert!(other.apple_marker().exists());
        drop(sibling);
        other.erase_with_apple_webkit(|id| {
            assert_eq!(id, other.id());
            Ok(())
        })?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn apple_store_markers_cannot_redirect_erasure() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::reserve(root.path(), Uuid::new_v4())?;
        let unrelated = root.path().join("unrelated");
        fs::write(&unrelated, b"unchanged")?;
        std::os::unix::fs::symlink(&unrelated, store.apple_marker())?;
        assert!(store.claim_apple_webkit().is_err());
        assert!(
            store
                .erase_with_apple_webkit(|_| panic!("invalid marker"))
                .is_err()
        );
        assert_eq!(fs::read(unrelated)?, b"unchanged");
        assert!(store.marker().exists());
        Ok(())
    }

    #[test]
    fn one_writer_per_engine_excludes_deletion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let owner = Uuid::new_v4();
        let store = Store::reserve(dir.path(), owner)?;
        let read = Store::recorded(dir.path(), owner, store.id())?;
        let cef = store.claim(Engine::Chromium)?;
        let gecko = read.claim(Engine::Gecko)?;
        let webkit = store.claim(Engine::WebKit)?;
        assert_ne!(cef.path(), gecko.path());
        assert_ne!(webkit.path(), gecko.path());
        assert_ne!(webkit.path(), cef.path());
        assert!(read.claim(Engine::WebKit).is_err());
        assert!(read.claim(Engine::Chromium).is_err());
        assert!(read.try_claim(Engine::Chromium)?.is_none());
        assert!(store.claim(Engine::Gecko).is_err());
        fs::write(gecko.path().join("entry"), b"value")?;
        assert!(read.erase().is_err());
        drop(gecko);
        assert!(store.erase().is_err());
        let again = store.claim(Engine::Gecko)?;
        assert_eq!(fs::read(again.path().join("entry"))?, b"value");
        drop((again, cef));
        assert!(read.erase().is_err());
        drop(webkit);
        read.erase()?;
        assert!(!store.root().exists());
        assert!(!store.marker().exists());
        store.erase()?;
        assert!(store.claim(Engine::Gecko).is_err());
        assert!(store.try_claim(Engine::Gecko).is_err());
        Ok(())
    }
    #[test]
    fn experimental_chromium_cannot_open_the_stock_profiles_cookies() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let stock = store.claim(Engine::Chromium)?;
        fs::write(stock.path().join("Cookies"), b"ordinary")?;
        let experiment = store.claim(Engine::ChromiumUblock)?;
        assert!(!experiment.path().join("Cookies").exists());
        assert_ne!(experiment.path(), stock.path());
        assert!(store.claim(Engine::ChromiumUblock).is_err());
        drop(stock);
        assert!(store.erase().is_err());
        drop(experiment);
        store.erase()?;
        assert!(!store.root().exists());
        Ok(())
    }

    #[test]
    fn erasure_requires_both_the_record_and_matching_owner() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let owner = Uuid::new_v4();
        let store = Store::reserve(dir.path(), owner)?;
        let stale = Store::recorded(dir.path(), Uuid::new_v4(), store.id())?;
        let keep = store.root().join("entry");
        fs::write(&keep, b"value")?;
        assert!(stale.claim(Engine::Chromium).is_err());
        assert!(stale.erase().is_err());
        fs::remove_file(store.marker())?;
        assert!(store.erase().is_err());
        assert_eq!(fs::read(&keep)?, b"value");
        Ok(())
    }
    #[test]
    fn resume_after_removing_the_generation_before_the_marker() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        fs::remove_dir(store.root())?;
        store.erase()?;
        assert!(!store.marker().exists());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn substituted_directories_never_redirect_writes_or_cleanup() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let base = tempfile::tempdir()?;
        let elsewhere = tempfile::tempdir()?;
        fs::write(elsewhere.path().join("other"), b"keep")?;
        let store = Store::reserve(base.path(), Uuid::new_v4())?;
        assert_eq!(
            fs::metadata(store.root())?.permissions().mode() & 0o777,
            0o700
        );
        symlink(elsewhere.path(), store.root().join("gecko"))?;
        assert!(store.claim(Engine::Gecko).is_err());
        store.erase()?;
        let other = Store::reserve(base.path(), Uuid::new_v4())?;
        fs::remove_dir(other.root())?;
        symlink(elsewhere.path(), other.root())?;
        assert!(other.claim(Engine::Chromium).is_err());
        assert!(other.erase().is_err());
        assert_eq!(fs::read(elsewhere.path().join("other"))?, b"keep");
        Ok(())
    }
}
