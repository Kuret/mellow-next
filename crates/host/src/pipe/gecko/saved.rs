//! Persistent Gecko data is opt-in. The host enforces the extension pin
//! before launch, since Firefox starts already installed extensions before
//! the Mellow chrome module gets to verify the bundled copy.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

mod compatibility;

const ADDON: &str = "uBlock0@raymondhill.net.xpi";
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

// Firefox starts installed extensions before the chrome module runs. Even
// a signed older copy must never run with the new engine. Replace the XPI
// itself under the profile lease, preserving the extension's UUID and data.
fn update(profile: &Path, binary: &Path) -> Result<()> {
    let source = resources(binary)?.join("mellow-ubo.xpi");
    let meta = fs::symlink_metadata(&source)?;
    ensure!(meta.is_file() && plain(&meta) && meta.len() <= LIMIT);
    // Keep an interrupted copy outside extensions/. On a retry either the
    // old or the fully verified current file must still be there.
    let mut pending = tempfile::NamedTempFile::new_in(profile)?;
    let mut input = fs::File::open(source)?.take(LIMIT + 1);
    ensure!(io::copy(&mut input, pending.as_file_mut())? == meta.len());
    pending.as_file().sync_all()?;
    ensure!(digest(pending.path())? == PIN);
    pending.persist(profile.join("extensions").join(ADDON))?;
    Ok(())
}

fn verify(profile: &Path, binary: &Path) -> Result<()> {
    let dir = profile.join("extensions");
    let Some(meta) = existing(&dir)? else {
        return Ok(());
    };
    ensure!(meta.is_dir() && plain(&meta));
    let mut upgrade = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        ensure!(entry.file_name() == ADDON);
        match digest(&entry.path())?.as_str() {
            PIN => (),
            PREVIOUS => upgrade = true,
            _ => anyhow::bail!("Unexpected Gecko extension"),
        }
    }
    if upgrade {
        update(profile, binary)?;
    }
    Ok(())
}

pub(in crate::pipe) struct Saved<'a>(&'a Path);
impl<'a> Saved<'a> {
    pub(in crate::pipe) fn prepare(path: &'a Path, binary: &Path) -> Result<Self> {
        compatibility::check(path, binary)?;
        verify(path, binary).context("Could not verify the saved Gecko extensions.")?;
        remove_session(path).context("Gecko could not clear its previous session.")?;
        Ok(Self(path))
    }
}
impl Drop for Saved<'_> {
    fn drop(&mut self) {
        // A crash or Windows sharing violation can interrupt removal. The
        // same check must succeed on the next launch before opening a page.
        let _ = remove_session(self.0);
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
        fs::write(dir.join(ADDON), b"bad").unwrap();
        assert!(Saved::prepare(data.path(), Path::new("firefox")).is_err());
        fs::rename(dir.join(ADDON), dir.join("other.xpi")).unwrap();
        assert!(Saved::prepare(data.path(), Path::new("firefox")).is_err());
        assert!(include_str!("../../../../../helpers/gecko/protection.js").contains(PIN));
        assert!(include_str!("../../../../../helpers/gecko/build.py").contains(PIN));
        assert!(include_str!("../../../../../scripts/tests/prior_gecko.py").contains(PREVIOUS));
    }

    #[cfg(feature = "patch-tests")]
    #[test]
    #[ignore = "requires both Mozilla-signed extension fixtures"]
    fn upgrade_signed_extension() -> Result<()> {
        let data = tempfile::tempdir()?;
        let root = data.path();
        let profile = root.join("profile");
        let extensions = profile.join("extensions");
        fs::create_dir_all(&extensions)?;
        let installed = extensions.join(ADDON);
        let prior = std::env::var_os("MELLOW_PRIOR_XPI").context("prior XPI")?;
        let current = std::env::var_os("MELLOW_CURRENT_XPI").context("current XPI")?;
        fs::copy(&prior, &installed)?;
        assert_eq!(digest(&installed)?, PREVIOUS);
        let runtime = root.join("runtime");
        fs::create_dir(&runtime)?;
        let binary = runtime.join("firefox");
        #[cfg(target_os = "macos")]
        let runtime = root.join("Resources");
        fs::create_dir_all(&runtime)?;
        let bundled = runtime.join("mellow-ubo.xpi");
        // Neither the missing XPI nor the old, still valid signature is
        // enough to authorize startup. Leave the old profile recoverable.
        assert!(Saved::prepare(&profile, &binary).is_err());
        fs::copy(prior, &bundled)?;
        assert!(Saved::prepare(&profile, &binary).is_err());
        fs::write(&bundled, b"truncated")?;
        assert!(Saved::prepare(&profile, &binary).is_err());
        assert_eq!(digest(&installed)?, PREVIOUS);
        fs::copy(current, &bundled)?;
        let extra = extensions.join("other.xpi");
        fs::copy(&bundled, &extra)?;
        assert!(Saved::prepare(&profile, &binary).is_err());
        assert_eq!(digest(&installed)?, PREVIOUS);
        fs::remove_file(extra)?;
        drop(Saved::prepare(&profile, &binary)?);
        assert_eq!(digest(&installed)?, PIN);
        drop(Saved::prepare(&profile, &binary)?);
        assert_eq!(fs::read_dir(&extensions)?.count(), 1);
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
