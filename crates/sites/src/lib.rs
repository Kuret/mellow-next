//! The browser owns a separate folder per opted-in storage partition.
//! The durable record is a random ID, never a path supplied by a tab,
//! imported profile, or network peer.
use anyhow::{Context, Result, ensure};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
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
    _former: Option<File>,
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
        if let Some(former) = &self._former {
            let _ = former.unlock();
        }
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
        let Some(writer) = try_writer(&base, name)? else {
            return Ok(None);
        };
        // An earlier build can still have its second Chromium profile open.
        let former = if engine == Engine::Chromium && directory(&base.join(FORMER_CHROMIUM))? {
            match try_writer(&base, FORMER_CHROMIUM)? {
                None => return Ok(None),
                lock => lock,
            }
        } else {
            None
        };
        let path = base.join(if former.is_some() {
            chromium_profile(&base)?
        } else {
            name
        });
        create_private(&path)?;
        Ok(Some(Lease {
            path,
            _writer: writer,
            _former: former,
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

/// Desktop builds with two Chromium engines kept the one with uBlock Origin
/// in its own folder. A Space now has one Chromium profile. Never merge the
/// two: the unused one stays as it is until `erase` removes the generation.
const FORMER_CHROMIUM: &str = "chromium-ubo";
const CHROMIUM_CHOICE: &str = "chromium.choice";

/// The caller holds both writer locks. The first launch with both folders
/// picks the one used last and records it, so a later clock change or a
/// restored backup cannot move the Space to its other sign-ins.
fn chromium_profile(base: &Path) -> Result<&'static str> {
    let names = [Engine::Chromium.directory(), FORMER_CHROMIUM];
    let [current, former] = [
        last_used(&base.join(names[0]))?,
        last_used(&base.join(names[1]))?,
    ];
    let (Some(current), Some(former)) = (current, former) else {
        return Ok(names[usize::from(former.is_some())]);
    };
    let record = base.join(CHROMIUM_CHOICE);
    if let Some(name) = recorded_choice(&record)?
        && let Some(name) = names.into_iter().find(|n| *n == name)
    {
        return Ok(name);
    }
    let name = names[usize::from(former >= current)];
    let next = record.with_extension("new");
    match fs::remove_file(&next) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut file = File::options().create_new(true).write(true).open(&next)?;
    writeln!(file, "{name}")?;
    file.sync_all()?;
    drop(file);
    fs::rename(next, record)?;
    #[cfg(unix)]
    File::open(base)?.sync_all()?;
    Ok(name)
}

fn recorded_choice(record: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(record) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => ensure!(result?.is_file(), "Invalid site data marker."),
    }
    let mut name = String::new();
    open_control(record, false)?
        .take(32)
        .read_to_string(&mut name)?;
    Ok(Some(name.trim_end().into()))
}

/// Chromium replaces these files on every run, at the latest when it quits.
/// A folder that was only created, without a profile in it, was never used.
fn last_used(profile: &Path) -> Result<Option<SystemTime>> {
    if !directory(profile)? || fs::read_dir(profile)?.next().is_none() {
        return Ok(None);
    }
    let mut last = fs::symlink_metadata(profile)?.modified()?;
    for name in ["Local State", "Default", "Default/Preferences"] {
        match fs::symlink_metadata(profile.join(name)) {
            Ok(meta) => last = last.max(meta.modified()?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Some(last))
}

fn try_writer(base: &Path, name: &str) -> Result<Option<File>> {
    let writer = open_control(&base.join(format!("{name}.lock")), true)?;
    match writer.try_lock() {
        Ok(()) => Ok(Some(writer)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.into()),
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
    /// A profile left by an earlier build, last used `age` seconds ago.
    fn previous(store: &Store, name: &str, age: u64) -> Result<PathBuf> {
        let path = store.root().join(name);
        create_private(&path)?;
        let stamp = SystemTime::now() - std::time::Duration::from_secs(age);
        for file in ["Local State", "Cookies"] {
            let mut file = File::create(path.join(file))?;
            write!(file, "{name}")?;
            file.set_modified(stamp)?;
        }
        let mut folder = File::options();
        #[cfg(unix)]
        folder.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x200_0000;
            folder
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        }
        folder.open(&path)?.set_modified(stamp)?;
        Ok(path)
    }

    #[test]
    fn a_space_keeps_its_only_chromium_profile_after_the_engines_merge() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for name in ["chromium", FORMER_CHROMIUM] {
            let store = Store::reserve(dir.path(), Uuid::new_v4())?;
            let path = previous(&store, name, 60)?;
            for _ in 0..2 {
                assert_eq!(store.claim(Engine::Chromium)?.path(), path);
            }
            assert!(!store.root().join(CHROMIUM_CHOICE).exists());
        }
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let fresh = store.claim(Engine::Chromium)?;
        assert_eq!(fresh.path(), store.root().join("chromium"));
        assert!(!store.root().join("chromium-ubo.lock").exists());
        Ok(())
    }

    #[test]
    fn the_last_used_chromium_profile_wins_once_and_the_other_stays_untouched() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (used, other) in [("chromium", FORMER_CHROMIUM), (FORMER_CHROMIUM, "chromium")] {
            let store = Store::reserve(dir.path(), Uuid::new_v4())?;
            let path = previous(&store, used, 60)?;
            let unused = previous(&store, other, 3600)?;
            assert_eq!(store.claim(Engine::Chromium)?.path(), path);
            // A changed clock or a restored backup makes the other look newer.
            previous(&store, other, 0)?;
            let lease = store.claim(Engine::Chromium)?;
            assert_eq!(lease.path(), path);
            assert_eq!(fs::read_to_string(path.join("Cookies"))?, used);
            assert_eq!(fs::read_to_string(unused.join("Cookies"))?, other);
            assert!(store.erase().is_err());
            drop(lease);
            store.erase()?;
            assert!(!path.exists() && !unused.exists());
        }
        Ok(())
    }

    #[test]
    fn an_empty_or_damaged_choice_never_hides_the_used_profile() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let path = previous(&store, FORMER_CHROMIUM, 60)?;
        // An earlier build reserved this folder but never opened a page.
        create_private(&store.root().join("chromium"))?;
        assert_eq!(store.claim(Engine::Chromium)?.path(), path);
        previous(&store, "chromium", 3600)?;
        let record = store.root().join(CHROMIUM_CHOICE);
        for damaged in ["", "../elsewhere\n", "gecko\n"] {
            fs::write(&record, damaged)?;
            assert_eq!(store.claim(Engine::Chromium)?.path(), path);
            assert_eq!(fs::read_to_string(&record)?, "chromium-ubo\n");
        }
        fs::remove_file(&record)?;
        fs::create_dir(&record)?;
        assert!(store.claim(Engine::Chromium).is_err());
        #[cfg(unix)]
        {
            fs::remove_dir(&record)?;
            std::os::unix::fs::symlink(path.join("Cookies"), &record)?;
            assert!(store.claim(Engine::Chromium).is_err());
        }
        Ok(())
    }

    #[test]
    fn an_earlier_build_with_either_profile_open_blocks_the_merged_one() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        previous(&store, "chromium", 60)?;
        previous(&store, FORMER_CHROMIUM, 3600)?;
        for name in ["chromium", FORMER_CHROMIUM] {
            let open = try_writer(&store.root(), name)?;
            assert!(open.is_some());
            assert!(store.try_claim(Engine::Chromium)?.is_none());
        }
        assert!(store.try_claim(Engine::Chromium)?.is_some());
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
