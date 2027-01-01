//! Each disposable helper home has a matching, locked marker next to it.
//! Saved sites, credentials and the actual downloads folder never live here.
//! Chromium with uBlock Origin also needs a folder for the site data of a
//! session that keeps none. The browser puts those in its own data folder.
//! A crash releases the OS lock without running Drop. The next launch can
//! reclaim the home without guessing which PID or process name is current.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

const RANDOM: usize = 10;

fn plain(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        info.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            == 0
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        !info.is_symlink()
            && info.uid() == rustix::process::geteuid().as_raw()
            && info.mode() & 0o077 == 0
    }
}

#[cfg(unix)]
fn unix_root(temp: &Path) -> PathBuf {
    temp.join(format!(
        "mellow-next-{}",
        rustix::process::geteuid().as_raw()
    ))
}

fn helper_parent(temp: &Path) -> &Path {
    #[cfg(unix)]
    {
        // Chromium creates a socket under the helper's private TMPDIR and
        // aborts the browser process if the *byte* path won't fit in sun_path.
        // Leave the full name and terminator available. This also covers
        // Gecko's shorter wayland-0 socket. Never shorten a saved profile.
        let capacity = if cfg!(target_os = "linux") { 108 } else { 104 };
        let suffix = "/cef-".len() + RANDOM + "/org.chromium.Chromium.XXXXXX/SingletonSocket".len();
        if !temp.is_absolute() || unix_root(temp).as_os_str().len() + suffix >= capacity {
            return Path::new("/tmp");
        }
    }
    temp
}

fn root_in(temp: &Path) -> io::Result<PathBuf> {
    #[cfg(unix)]
    let path = unix_root(temp);
    #[cfg(windows)]
    let path = temp.join("MellowNextTemp");
    private(path)
}

fn private(path: PathBuf) -> io::Result<PathBuf> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let info = path.symlink_metadata()?;
    if info.is_dir() && plain(&info) {
        Ok(path)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn stem(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".lease")?;
    let (kind, id) = name.split_once('-')?;
    ((matches!(kind, "cef" | "gecko" | "webkit" | "ladybird")
        || (cfg!(windows) && kind == "graphics"))
        && id.len() == RANDOM
        && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then_some(name)
}

fn contents(name: &str) -> String {
    format!("Mellow Next disposable renderer v1\n{name}\n")
}

fn remove(home: &Path, marker: &Path) -> io::Result<()> {
    // Refuse to traverse an unexpected directory, even with a valid marker.
    match home.symlink_metadata() {
        Ok(info) if info.is_dir() && plain(&info) => fs::remove_dir_all(home)?,
        Ok(_) => return Err(io::ErrorKind::PermissionDenied.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::remove_file(marker)
}

fn stale(entry: fs::DirEntry) -> io::Result<bool> {
    let file_name = entry.file_name();
    let Some(name) = file_name.to_str().and_then(stem) else {
        return Ok(false);
    };
    let expected = contents(name);
    let marker = entry.path();
    let info = marker.symlink_metadata()?;
    if !info.is_file() || !plain(&info) || info.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut options = File::options();
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut handle = options.read(true).write(true).open(&marker)?;
    if handle.try_lock().is_err() || !plain(&handle.metadata()?) {
        return Ok(false);
    }
    let mut bytes = vec![0; expected.len()];
    handle.read_exact(&mut bytes)?;
    if bytes != expected.as_bytes() {
        return Ok(false);
    }
    remove(&marker.with_file_name(name), &marker)?;
    Ok(true)
}

fn sweep(base: &Path) -> io::Result<usize> {
    let mut count = 0;
    for marker in fs::read_dir(base)?.flatten() {
        // A directory can be busy on Windows or already gone after a race
        // with another process. Keep a failed lease for the next launch.
        if stale(marker).unwrap_or(false) {
            count += 1;
        }
    }
    Ok(count)
}

/// The homes of helpers, which hold the temporary profiles of other engines.
/// Run this at startup, before any page opens.
pub fn cleanup_temporary_profiles() -> io::Result<usize> {
    let temp = std::env::temp_dir();
    let parent = helper_parent(&temp);
    let count = sweep(&root_in(parent)?)?;
    // A previous build may have crashed while using the long path.
    #[cfg(unix)]
    if parent != temp && temp.is_absolute() && unix_root(&temp).is_dir() {
        return Ok(count + sweep(&root_in(&temp)?)?);
    }
    Ok(count)
}

/// The data folder of the running browser. Tests and the lab have none.
static DATA: OnceLock<PathBuf> = OnceLock::new();

fn sites_in(data: &Path) -> io::Result<PathBuf> {
    private(std::path::absolute(data)?.join("temporary-sites"))
}

/// Keep the site data of sessions that save none in this data folder, and
/// delete what a crashed browser left there. Call this before any page opens.
pub fn keep_temporary_sites_in(data: &Path) -> io::Result<usize> {
    // Even if this fails. Pages then report it. They never use another place.
    let _ = DATA.set(data.to_owned());
    sweep(&sites_in(data)?)
}

pub(super) struct TemporaryHome {
    path: PathBuf,
    marker: PathBuf,
    _lease: File,
}

impl TemporaryHome {
    pub(super) fn new(label: &str) -> io::Result<Self> {
        Self::create(&root_in(helper_parent(&std::env::temp_dir()))?, label)
    }

    /// A separate folder for site data. None if the helper can use its home.
    pub(super) fn sites() -> io::Result<Option<Self>> {
        DATA.get()
            .map(|data| Self::create(&sites_in(data)?, "CEF"))
            .transpose()
    }

    fn create(root: &Path, label: &str) -> io::Result<Self> {
        let prefix = match label {
            "CEF" => "cef-",
            "Gecko" => "gecko-",
            "WebKit" => "webkit-",
            "Ladybird" => "ladybird-",
            #[cfg(windows)]
            "Graphics" => "graphics-",
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let mut builder = tempfile::Builder::new();
        let mut options = File::options();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            builder.permissions(fs::Permissions::from_mode(0o700));
            options.mode(0o600);
        }
        let home = builder.prefix(prefix).rand_bytes(RANDOM).tempdir_in(root)?;
        let name = home.path().file_name().unwrap().to_str().unwrap();
        let marker = home.path().with_extension("lease");
        let mut handle = options
            .create_new(true)
            .read(true)
            .write(true)
            .open(&marker)?;
        // An empty or partial marker never authorizes removal. Acquire the
        // exclusive lock before publishing the identifying bytes.
        let mut publish = || -> io::Result<()> {
            handle.try_lock()?;
            handle.write_all(contents(name).as_bytes())
        };
        if let Err(e) = publish() {
            let _ = fs::remove_file(&marker);
            return Err(e);
        }
        Ok(Self {
            path: home.keep(),
            marker,
            _lease: handle,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryHome {
    fn drop(&mut self) {
        // Windows subprocesses can hold files briefly after job shutdown.
        #[cfg(windows)]
        for delay in [10, 25, 50, 100, 200, 400, 800] {
            if remove(&self.path, &self.marker).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        let _ = remove(&self.path, &self.marker);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, thread};

    #[test]
    #[cfg(unix)]
    fn fit_sockets_without_truncating_the_path() {
        let short = Path::new("/tmp/mellow-test");
        assert_eq!(helper_parent(short), short);
        let long = short.join("ä".repeat(26));
        assert_eq!(helper_parent(&long), Path::new("/tmp"));
        let deep = Path::new("/var/folders/11/long-profile-selected-by-the-system/T");
        assert_eq!(helper_parent(deep), Path::new("/tmp"));
        assert_eq!(helper_parent(Path::new("tmp")), Path::new("/tmp"));
    }

    #[test]
    fn a_new_launch_reclaims_only_abandoned_homes() -> io::Result<()> {
        const FLAG: &str = "MELLOW_TEST_EXIT_WITHOUT_DROP";
        if let Some(dir) = std::env::var_os(FLAG) {
            let base = root_in(Path::new(&dir))?;
            let first = TemporaryHome::create(&base, "Gecko")?;
            let second = TemporaryHome::create(&base, "CEF")?;
            let _third = TemporaryHome::create(&base, "WebKit")?;
            let _fourth = TemporaryHome::create(&base, "Ladybird")?;
            fs::write(first.path().join("test"), b"temporary")?;
            fs::create_dir(second.path().join("transfers"))?;
            // No destructors run, just as on a crash.
            std::process::exit(19);
        }
        let temp = tempfile::tempdir()?;
        let root = root_in(temp.path())?;
        let live = TemporaryHome::create(&root, "Gecko")?;
        let saved = temp.path().join("sites");
        fs::create_dir(&saved)?;
        fs::write(saved.join("state"), b"keep")?;
        fs::write(live.path().join("open"), b"active")?;
        assert_eq!(sweep(&root)?, 0);
        let status = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "pipe::temporary::tests::a_new_launch_reclaims_only_abandoned_homes",
            ])
            .env(FLAG, temp.path())
            .status()?;
        assert_eq!(status.code(), Some(19));
        assert_eq!(fs::read_dir(&root)?.count(), 10);
        assert_eq!(sweep(&root)?, 4);
        assert_eq!(sweep(&root)?, 0);
        assert_eq!(fs::read(live.path().join("open"))?, b"active");
        assert_eq!(fs::read(saved.join("state"))?, b"keep");
        drop(live);
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_crash_leaves_site_data_only_until_the_next_launch() -> io::Result<()> {
        const FLAG: &str = "MELLOW_TEST_LEAVE_SITE_DATA";
        if let Some(data) = std::env::var_os(FLAG) {
            // The folder is only set once per process.
            assert!(TemporaryHome::sites()?.is_none());
            assert_eq!(keep_temporary_sites_in(Path::new(&data))?, 0);
            let sites = TemporaryHome::sites()?.unwrap();
            fs::write(sites.path().join("Cookies"), b"signed in")?;
            std::process::exit(23);
        }
        let data = tempfile::tempdir()?;
        fs::create_dir(data.path().join("sites"))?;
        fs::write(data.path().join("sites/Cookies"), b"saved")?;
        let root = data.path().join("temporary-sites");
        let status = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "pipe::temporary::tests::a_crash_leaves_site_data_only_until_the_next_launch",
            ])
            .env(FLAG, data.path())
            .status()?;
        assert_eq!(status.code(), Some(23));
        let folders: Vec<_> = fs::read_dir(&root)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<_, _>>()?;
        assert_eq!(folders.len(), 2);
        let sites = folders.iter().find(|path| path.is_dir()).unwrap();
        assert_eq!(fs::read(sites.join("Cookies"))?, b"signed in");
        #[cfg(unix)]
        for path in [&root, sites] {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(path.metadata()?.mode() & 0o777, 0o700);
        }
        // What the next launch does. The saved site data stays.
        assert_eq!(sweep(&sites_in(data.path())?)?, 1);
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        assert_eq!(fs::read(data.path().join("sites/Cookies"))?, b"saved");
        Ok(())
    }

    #[test]
    fn reject_an_empty_or_forged_marker() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let base = root_in(temp.path())?;
        let dir = TemporaryHome::create(&base, "CEF")?;
        let path = dir.path().to_owned();
        let marker = dir.marker.clone();
        // Simulate an interrupted launch. A live lease blocks the second
        // handle on Windows and would itself explain a skipped sweep on Unix.
        dir._lease.unlock()?;
        let body = fs::read(&marker)?;
        let elsewhere = base.join("cef-0000000000.lease");
        fs::write(&elsewhere, &body)?;
        let keep = elsewhere.with_extension("");
        fs::create_dir(&keep)?;
        fs::write(&marker, b"")?;
        assert_eq!(sweep(&base)?, 0);
        assert!(path.exists() && keep.exists());
        drop(dir);
        assert!(keep.exists() && elsewhere.exists());
        for name in [
            "..",
            "cef-1234567890",
            "saved-1234567890.lease",
            "cef-../0000000.lease",
        ] {
            assert!(stem(name).is_none());
        }
        Ok(())
    }

    #[test]
    fn concurrent_startups_cannot_claim_a_new_profile() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let base = root_in(temp.path())?;
        thread::scope(|s| {
            let mut workers = vec![];
            for _ in 0..4 {
                workers.push(s.spawn(|| -> io::Result<()> {
                    for _ in 0..24 {
                        let tab = TemporaryHome::create(&base, "CEF")?;
                        sweep(&base)?;
                        assert!(tab.path().is_dir());
                        assert!(tab.marker.is_file());
                    }
                    Ok(())
                }));
            }
            for w in workers {
                w.join().unwrap()?;
            }
            Ok::<_, io::Error>(())
        })?;
        sweep(&base)?;
        assert_eq!(fs::read_dir(base)?.count(), 0);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_redirected_roots_or_profiles() -> io::Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir()?;
        let root = root_in(temp.path())?;
        let outside = temp.path().join("elsewhere");
        fs::create_dir(&outside)?;
        fs::write(outside.join("keep"), b"keep")?;
        let tab = TemporaryHome::create(&root, "Gecko")?;
        let path = tab.path().to_owned();
        fs::remove_dir(&path)?;
        symlink(&outside, &path)?;
        drop(tab);
        assert_eq!(sweep(&root)?, 0);
        assert!(path.is_symlink() && outside.join("keep").exists());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
        assert!(root_in(temp.path()).is_err());
        fs::remove_dir_all(&root)?;
        symlink(&outside, &root)?;
        assert!(root_in(temp.path()).is_err());
        assert!(outside.join("keep").exists());
        Ok(())
    }
}
