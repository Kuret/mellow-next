//! Admit known old Gecko add-ons only so the helper can uninstall them before opening a page.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

mod compatibility;

const LEGACY_XPI: &str = "uBlock0@raymondhill.net.xpi";
const PIN: &str = "8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe";
// Mozilla-signed 1.78.0. Only use this pin to recognize an upgrade.
const PREVIOUS: &str = "47351e2b1a14e7843153a2b8a7dc16d58b9152348abbf81562b631c818d06c2d";
const LIMIT: u64 = 8 * 1024 * 1024;

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE: u32 = 0x400;
        meta.file_attributes() & REPARSE == 0
    }
    #[cfg(not(windows))]
    {
        !meta.is_symlink()
    }
}

fn existing(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn digest(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_file() && plain(&meta) && meta.len() <= LIMIT);
    let mut reader = fs::File::open(path)?.take(LIMIT + 1);
    let mut hash = Sha256::new();
    ensure!(io::copy(&mut reader, &mut hash)? == meta.len());
    Ok(format!("{:x}", hash.finalize()))
}

fn resources(binary: &Path) -> Result<PathBuf> {
    let dir = binary.parent().context("Missing Gecko runtime directory")?;
    #[cfg(target_os = "macos")]
    let dir = dir
        .parent()
        .context("Missing Gecko bundle")?
        .join("Resources");
    Ok(dir.to_path_buf())
}

fn verified_legacy_extension(profile: &Path) -> Result<bool> {
    let dir = profile.join("extensions");
    let Some(meta) = existing(&dir)? else {
        return Ok(false);
    };
    ensure!(meta.is_dir() && plain(&meta));
    let mut legacy = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        ensure!(entry.file_name() == LEGACY_XPI);
        match digest(&entry.path())?.as_str() {
            PIN | PREVIOUS => legacy = true,
            _ => anyhow::bail!("Unexpected Gecko extension"),
        }
    }
    Ok(legacy)
}

pub(in crate::pipe) struct Saved<'a> {
    pub(super) path: &'a Path,
    legacy: bool,
}
impl<'a> Saved<'a> {
    pub(in crate::pipe) fn prepare(path: &'a Path, binary: &Path) -> Result<Self> {
        compatibility::check(path, binary)?;
        let legacy = verified_legacy_extension(path)
            .context("Could not verify the saved Gecko extensions.")?;
        remove_session(path).context("Gecko could not clear its previous session.")?;
        Ok(Self { path, legacy })
    }

    pub(super) fn configure(&self, command: &mut Command) {
        // An in-place upgrade can keep Firefox's build ID and install path.
        // Its startup cache then runs the old helper, which still requires
        // the bundled XPI. Let Gecko rebuild that cache until it uninstalls
        // the verified legacy add-on.
        if self.legacy {
            command.env("MOZ_PURGE_CACHES", "1");
        }
    }
}
impl Drop for Saved<'_> {
    fn drop(&mut self) {
        // A crash or Windows sharing violation can interrupt removal. The
        // same check must succeed on the next launch before opening a page.
        let _ = remove_session(self.path);
    }
}

// The shared tab list is the sole source of restored tabs. Never let a
// native restore file trigger additional navigations on the next launch.
fn remove_session(profile: &Path) -> Result<()> {
    for name in [
        "sessionstore.jsonlz4",
        "sessionstore.js",
        "sessionstore.bak",
    ] {
        let file = profile.join(name);
        if existing(&file)?.is_some() {
            fs::remove_file(file)?;
        }
    }
    let dir = profile.join("sessionstore-backups");
    if let Some(meta) = existing(&dir)? {
        ensure!(meta.is_dir() && plain(&meta));
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verify_already_installed_extensions_before_firefox_can_start() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("extensions");
        fs::create_dir(&dir).unwrap();
        assert!(Saved::prepare(data.path(), Path::new("firefox")).is_ok());
        fs::write(dir.join(LEGACY_XPI), b"bad").unwrap();
        assert!(Saved::prepare(data.path(), Path::new("firefox")).is_err());
        fs::rename(dir.join(LEGACY_XPI), dir.join("other.xpi")).unwrap();
        assert!(Saved::prepare(data.path(), Path::new("firefox")).is_err());
    }

    fn purges_cache(saved: &Saved<'_>) -> bool {
        let mut command = Command::new("firefox");
        saved.configure(&mut command);
        command.get_envs().any(|(key, value)| {
            key == "MOZ_PURGE_CACHES" && value == Some(std::ffi::OsStr::new("1"))
        })
    }

    #[test]
    fn only_a_legacy_profile_needs_fresh_startup_scripts() -> Result<()> {
        let data = tempfile::tempdir()?;
        let path = data.path();
        let binary = Path::new("firefox");
        assert!(!purges_cache(&Saved::prepare(path, binary)?));
        fs::create_dir(path.join("extensions"))?;
        assert!(!purges_cache(&Saved::prepare(path, binary)?));
        assert!(purges_cache(&Saved { path, legacy: true }));
        Ok(())
    }

    #[test]
    #[ignore = "requires MELLOW_GECKO_PRIOR from the previous package"]
    fn rebuild_startup_cache_until_gecko_removes_the_verified_xpi() -> Result<()> {
        let prior = PathBuf::from(std::env::var_os("MELLOW_GECKO_PRIOR").unwrap());
        let data = tempfile::tempdir()?;
        let path = data.path();
        fs::create_dir(path.join("extensions"))?;
        let xpi = path.join("extensions").join(LEGACY_XPI);
        fs::copy(resources(&prior)?.join("mellow-ubo.xpi"), &xpi)?;
        for _ in 0..2 {
            assert!(purges_cache(&Saved::prepare(path, &prior)?));
        }
        fs::remove_file(xpi)?;
        assert!(!purges_cache(&Saved::prepare(path, &prior)?));
        Ok(())
    }

    #[test]
    fn discard_native_restore_files_before_launch_and_after_quit() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path();
        let cookie = path.join("cookies.sqlite");
        let state = path.join("sessionstore.jsonlz4");
        let backups = path.join("sessionstore-backups");
        fs::write(&cookie, "kept").unwrap();
        fs::write(&state, "old").unwrap();
        let guard = Saved::prepare(path, Path::new("firefox")).unwrap();
        assert!(!state.exists());
        fs::create_dir(&backups).unwrap();
        fs::write(backups.join("recovery.jsonlz4"), "draft").unwrap();
        fs::write(&state, "new").unwrap();
        drop(guard);
        assert!(!backups.exists() && !state.exists());
        assert_eq!(fs::read_to_string(cookie).unwrap(), "kept");
    }

    #[cfg(unix)]
    #[test]
    fn never_clean_a_redirected_folder() {
        let data = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("keep"), "keep").unwrap();
        std::os::unix::fs::symlink(other.path(), data.path().join("sessionstore-backups")).unwrap();
        assert!(Saved::prepare(data.path(), Path::new("firefox")).is_err());
        assert!(other.path().join("keep").exists());
    }
}
