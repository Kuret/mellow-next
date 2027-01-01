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
    /// Where a Space records which Chromium profile is its own.
    choice: Option<(PathBuf, &'static str)>,
    _writer: File,
    _former: Option<File>,
    _generation: File,
}
impl Lease {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Call this once a page has opened from the profile, and no earlier. A
    /// start that fails must not decide which sign-ins a Space keeps.
    pub fn opened_page(&self) -> Result<()> {
        let Some((base, name)) = &self.choice else {
            return Ok(());
        };
        let record = base.join(CHROMIUM_CHOICE);
        if recorded_choice(&record)? == Some(name) {
            return Ok(());
        }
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
        Ok(())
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
        let name = if former.is_some() {
            chromium_profile(&base)?
        } else {
            name
        };
        let path = base.join(name);
        create_private(&path)?;
        Ok(Some(Lease {
            path,
            choice: (engine == Engine::Chromium).then_some((base, name)),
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
/// Of two equally good profiles, the last one wins.
const CHROMIUM_PROFILES: [&str; 2] = ["chromium", FORMER_CHROMIUM];
const CHROMIUM_CHOICE: &str = "chromium.choice";

/// The caller holds both writer locks. A recorded choice stands as long as
/// its folder does, so a later clock change, a restored backup or a while on
/// an earlier build cannot move the Space to other sign-ins. A folder that
/// can't be read is an error, never a reason to open the other one.
fn chromium_profile(base: &Path) -> Result<&'static str> {
    if let Some(name) = recorded_choice(&base.join(CHROMIUM_CHOICE))?
        && last_used(&base.join(name))?.is_some()
    {
        return Ok(name);
    }
    // Without a record, this is the first page since the engines merged or
    // the chosen folder is gone. The profile that a site has used comes
    // first, then the newest.
    let mut best = None;
    for name in CHROMIUM_PROFILES {
        let path = base.join(name);
        if let Some(last) = last_used(&path)? {
            best = best.max(Some((holds_site_data(&path), last, name)));
        }
    }
    Ok(best.map_or(CHROMIUM_PROFILES[0], |(_, _, name)| name))
}

fn recorded_choice(record: &Path) -> Result<Option<&'static str>> {
    match fs::symlink_metadata(record) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => ensure!(result?.is_file(), "Invalid site data marker."),
    }
    let mut name = String::new();
    open_control(record, false)?
        .take(32)
        .read_to_string(&mut name)?;
    Ok(CHROMIUM_PROFILES
        .into_iter()
        .find(|known| *known == name.trim_end()))
}

/// Whether any site left something in this profile. Chromium creates its
/// databases before the first page, and the start-up check with uBlock Origin
/// comes in between, so the files alone prove nothing. Both tables are also
/// empty after visits that stored nothing. Then there is nothing to lose.
fn holds_site_data(profile: &Path) -> bool {
    let found = |file: &str, query: &str| -> Option<bool> {
        let path = profile.join("Default").join(file);
        if !path.try_exists().ok()? {
            return Some(false);
        }
        // Look without writing, not even a journal. This can be the folder
        // that stays unused. The writer lock keeps Chromium out meanwhile.
        let path = path
            .to_str()?
            .replace('\\', "/")
            .replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23");
        let path = format!("file:///{}?immutable=1", path.trim_start_matches('/'));
        use rusqlite::OpenFlags;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        rusqlite::Connection::open_with_flags(path, flags)
            .ok()?
            .query_row(query, [], |row| row.get(0))
            .ok()
    };
    // A database we can't read was still written by someone. Windows has the
    // cookies in the second place.
    ["Cookies", "Network/Cookies"]
        .iter()
        .any(|file| found(file, "SELECT EXISTS (SELECT 1 FROM cookies)").unwrap_or(true))
        || found(
            "WebStorage/QuotaManager",
            "SELECT EXISTS (SELECT 1 FROM buckets WHERE storage_key LIKE 'http%')",
        )
        .unwrap_or(true)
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
    /// A profile of an earlier build in which a site left a cookie, last used
    /// `age` seconds ago.
    fn previous(store: &Store, name: &str, age: u64) -> Result<PathBuf> {
        let path = attempted(store, name, age)?;
        let cookies = rusqlite::Connection::open(path.join("Default/Cookies"))?;
        cookies.execute("DELETE FROM cookies", [])?;
        cookies.execute("INSERT INTO cookies VALUES ('site.example')", [])?;
        drop(cookies);
        date(&path, age)?;
        Ok(path)
    }

    /// The same, from a start that stopped before it opened a page. Chromium
    /// has already created all of its databases by then.
    fn attempted(store: &Store, name: &str, age: u64) -> Result<PathBuf> {
        let path = store.root().join(name);
        create_private(&path)?;
        fs::create_dir_all(path.join("Default/WebStorage"))?;
        fs::write(path.join("Local State"), name)?;
        rusqlite::Connection::open(path.join("Default/Cookies"))?
            .execute_batch("CREATE TABLE IF NOT EXISTS cookies (host_key TEXT)")?;
        rusqlite::Connection::open(path.join("Default/WebStorage/QuotaManager"))?.execute_batch(
            "CREATE TABLE IF NOT EXISTS buckets (storage_key TEXT);
             INSERT INTO buckets VALUES ('chrome-extension://ublock/')",
        )?;
        date(&path, age)?;
        Ok(path)
    }

    fn date(profile: &Path, age: u64) -> Result<()> {
        let stamp = SystemTime::now() - std::time::Duration::from_secs(age);
        for path in [
            profile.join("Local State"),
            profile.join("Default"),
            profile.to_owned(),
        ] {
            let mut options = File::options();
            #[cfg(unix)]
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
                const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x200_0000;
                options
                    .access_mode(FILE_WRITE_ATTRIBUTES)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
            }
            options.open(path)?.set_modified(stamp)?;
        }
        Ok(())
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
            // Only a page that opened makes it this Space's profile for good.
            assert!(!store.root().join(CHROMIUM_CHOICE).exists());
            store.claim(Engine::Chromium)?.opened_page()?;
            let record = fs::read_to_string(store.root().join(CHROMIUM_CHOICE))?;
            assert_eq!(record, format!("{name}\n"));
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
            fs::write(unused.join("note"), other)?;
            date(&unused, 3600)?;
            let lease = store.claim(Engine::Chromium)?;
            assert_eq!(lease.path(), path);
            lease.opened_page()?;
            drop(lease);
            // A changed clock or a restored backup makes the other look newer.
            previous(&store, other, 0)?;
            let lease = store.claim(Engine::Chromium)?;
            assert_eq!(lease.path(), path);
            assert!(!path.join("note").exists());
            assert_eq!(fs::read_to_string(unused.join("note"))?, other);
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
            let lease = store.claim(Engine::Chromium)?;
            assert_eq!(lease.path(), path);
            lease.opened_page()?;
            assert_eq!(fs::read_to_string(&record)?, "chromium-ubo\n");
        }
        fs::remove_file(&record)?;
        fs::create_dir(&record)?;
        assert!(store.claim(Engine::Chromium).is_err());
        #[cfg(unix)]
        {
            fs::remove_dir(&record)?;
            std::os::unix::fs::symlink(path.join("Local State"), &record)?;
            assert!(store.claim(Engine::Chromium).is_err());
        }
        Ok(())
    }

    #[test]
    fn going_back_to_an_earlier_build_for_a_while_keeps_the_sign_ins() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (only, other) in [(FORMER_CHROMIUM, "chromium"), ("chromium", FORMER_CHROMIUM)] {
            let store = Store::reserve(dir.path(), Uuid::new_v4())?;
            let path = previous(&store, only, 3600)?;
            let lease = store.claim(Engine::Chromium)?;
            assert_eq!(lease.path(), path);
            lease.opened_page()?;
            drop(lease);
            // The earlier build opens its other engine in a folder of its own.
            previous(&store, other, 0)?;
            for _ in 0..2 {
                let lease = store.claim(Engine::Chromium)?;
                assert_eq!(lease.path(), path);
                lease.opened_page()?;
            }
        }
        Ok(())
    }

    #[test]
    fn a_start_that_never_opened_a_page_loses_to_the_profile_in_use() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (used, failed) in [("chromium", FORMER_CHROMIUM), (FORMER_CHROMIUM, "chromium")] {
            let store = Store::reserve(dir.path(), Uuid::new_v4())?;
            let path = previous(&store, used, 3600)?;
            attempted(&store, failed, 0)?;
            assert_eq!(store.claim(Engine::Chromium)?.path(), path);
            // A cookie isn't the only thing that a site can leave.
            rusqlite::Connection::open(path.join("Default/Cookies"))?
                .execute("DELETE FROM cookies", [])?;
            rusqlite::Connection::open(path.join("Default/WebStorage/QuotaManager"))?
                .execute("INSERT INTO buckets VALUES ('https://site.example/')", [])?;
            assert_eq!(store.claim(Engine::Chromium)?.path(), path);
        }
        // On Windows, Chromium keeps its cookies one folder deeper.
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let path = previous(&store, "chromium", 3600)?;
        fs::create_dir(path.join("Default/Network"))?;
        fs::rename(
            path.join("Default/Cookies"),
            path.join("Default/Network/Cookies"),
        )?;
        date(&path, 3600)?;
        attempted(&store, FORMER_CHROMIUM, 0)?;
        assert_eq!(store.claim(Engine::Chromium)?.path(), path);
        // Without site data in either, nothing is at stake. Take the newest.
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        attempted(&store, "chromium", 3600)?;
        let newest = attempted(&store, FORMER_CHROMIUM, 60)?;
        assert_eq!(store.claim(Engine::Chromium)?.path(), newest);
        Ok(())
    }

    #[test]
    fn a_crash_before_the_choice_is_recorded_leads_to_the_same_profile() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let path = previous(&store, FORMER_CHROMIUM, 60)?;
        previous(&store, "chromium", 3600)?;
        let record = store.root().join(CHROMIUM_CHOICE);
        assert_eq!(store.claim(Engine::Chromium)?.path(), path);
        assert!(!record.exists());
        // The second crash came halfway through writing the record.
        fs::write(record.with_extension("new"), "chrom")?;
        let lease = store.claim(Engine::Chromium)?;
        assert_eq!(lease.path(), path);
        lease.opened_page()?;
        assert_eq!(fs::read_to_string(&record)?, "chromium-ubo\n");
        assert!(!record.with_extension("new").exists());
        Ok(())
    }

    #[test]
    fn a_deleted_profile_gives_way_but_an_unreadable_one_is_an_error() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::reserve(dir.path(), Uuid::new_v4())?;
        let chosen = previous(&store, FORMER_CHROMIUM, 60)?;
        let other = previous(&store, "chromium", 3600)?;
        store.claim(Engine::Chromium)?.opened_page()?;
        // Something else is in its place. Opening the other would look like
        // being signed out everywhere, without a word about why.
        let aside = dir.path().join("aside");
        fs::rename(&chosen, &aside)?;
        fs::write(&chosen, "")?;
        assert!(store.claim(Engine::Chromium).is_err());
        fs::remove_file(&chosen)?;
        fs::rename(&aside, &chosen)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let access = |mode| fs::set_permissions(&chosen, fs::Permissions::from_mode(mode));
            access(0)?;
            // The superuser can read it anyway.
            if fs::read_dir(&chosen).is_err() {
                assert!(store.claim(Engine::Chromium).is_err());
            }
            access(0o700)?;
        }
        assert_eq!(store.claim(Engine::Chromium)?.path(), chosen);
        // An unusable spare can't stop the profile in use.
        fs::rename(&other, &aside)?;
        fs::write(&other, "")?;
        assert_eq!(store.claim(Engine::Chromium)?.path(), chosen);
        fs::remove_file(&other)?;
        fs::rename(&aside, &other)?;
        fs::remove_dir_all(&chosen)?;
        let lease = store.claim(Engine::Chromium)?;
        assert_eq!(lease.path(), other);
        lease.opened_page()?;
        let record = fs::read_to_string(store.root().join(CHROMIUM_CHOICE))?;
        assert_eq!(record, "chromium\n");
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
