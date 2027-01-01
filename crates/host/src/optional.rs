//! Device-only Linux engine choices. Local and paired profiles can share one
//! installation. Freeze the helper path for the entire browser process so
//! changing the setting cannot move an open tab to a different engine.

use anyhow::Context;
use rustix::{
    fs::{Mode, OFlags, open},
    process::geteuid,
};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Choices {
    pub webkit: bool,
    /// Earlier builds stored a second Chromium engine here. Chromium now
    /// always uses the runtime in the package. Keep the saved word, so an
    /// older build still finds its own setting in this data folder.
    former_chromium: bool,
}

impl Choices {
    fn from_dir(dir: &Path) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = match open(dir.join(FILE), flags, Mode::empty()) {
            Ok(fd) => fs::File::from(fd),
            Err(rustix::io::Errno::NOENT) => return Ok(Self::default()),
            Err(err) => return Err(err.into()),
        };
        let info = file.metadata()?;
        if !info.is_file() || info.uid() != geteuid().as_raw() || info.mode() & 0o022 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // No paths or command line options are accepted from the data directory.
        let mut bytes = vec![];
        file.take(32).read_to_end(&mut bytes)?;
        let (webkit, former_chromium) = match bytes.as_slice() {
            b"default\n" => (false, false),
            b"webkit\n" => (true, false),
            b"chromium-ubo\n" => (false, true),
            b"webkit chromium-ubo\n" => (true, true),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        Ok(Self {
            webkit,
            former_chromium,
        })
    }

    fn save(self, dir: &Path) -> io::Result<()> {
        let record = match (self.webkit, self.former_chromium) {
            (false, false) => "default",
            (true, false) => "webkit",
            (false, true) => "chromium-ubo",
            (true, true) => "webkit chromium-ubo",
        };
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(tmp, "{record}")?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(FILE))?;
        fs::File::open(dir)?.sync_all()
    }

    fn update(dir: &Path, webkit: bool) -> io::Result<Self> {
        let choices = Self {
            webkit,
            ..Self::from_dir(dir)?
        };
        choices.save(dir)?;
        Ok(choices)
    }
}

const FILE: &str = "linux-engines";

struct Launch {
    dir: PathBuf,
    bundle: PathBuf,
    saved: Choices,
}

impl Launch {
    fn bundled(&self) -> PathBuf {
        self.bundle.join("webkit/mellow-webkit")
    }
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();

pub fn configure(dir: &Path) -> anyhow::Result<()> {
    let bundle = env::current_exe()?
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
        .to_owned();
    let saved = Choices::from_dir(dir).context("Couldn’t read linux-engines in the browser data folder. Check the file and its permissions.")?;
    LAUNCH
        .set(Launch {
            dir: dir.to_owned(),
            bundle,
            saved,
        })
        .map_err(|_| anyhow::anyhow!("Optional engines are already configured."))?;
    // The WebKit runtime may be missing. Probe it before the UI thread starts.
    let _ = super::webkit_helper();
    Ok(())
}

pub fn saved() -> io::Result<Choices> {
    Choices::from_dir(&launch()?.dir)
}

fn launch() -> io::Result<&'static Launch> {
    LAUNCH
        .get()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))
}

fn override_path() -> Option<PathBuf> {
    env::var_os("MELLOW_WEBKIT").map(PathBuf::from)
}

pub fn webkit_overridden() -> bool {
    override_path().is_some()
}

/// The helper chosen for this launch, which may be missing or unusable.
pub(super) fn requested_webkit() -> Option<PathBuf> {
    resolve(LAUNCH.get(), override_path())
}

fn resolve(launch: Option<&Launch>, explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| {
        launch
            .filter(|launch| launch.saved.webkit)
            .map(Launch::bundled)
    })
}

pub fn webkit_requested_at_start() -> bool {
    requested_webkit().is_some()
}

/// May start the bundled WebKit helper. Run on a worker thread only in
/// response to a request to enable the option, never on a menu repaint.
pub fn webkit_available() -> bool {
    launch().is_ok_and(|launch| super::probe_webkit(&launch.bundled()))
}

pub fn save_webkit(enabled: bool) -> io::Result<Choices> {
    Choices::update(&launch()?.dir, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_change_waits_for_a_restart_and_keeps_the_former_chromium_word() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let launch = || -> io::Result<_> {
            Ok(Launch {
                dir: root.into(),
                bundle: root.join("bundle"),
                saved: Choices::from_dir(root)?,
            })
        };
        let initial = launch()?;
        assert_eq!(initial.saved, Choices::default());
        let explicit = Some(root.join("explicit"));
        assert_eq!(resolve(None, explicit.clone()), explicit);
        assert!(resolve(None, None).is_none());
        Choices::update(root, true)?;
        assert_eq!(resolve(Some(&initial), None), None);
        let webkit = launch()?;
        assert_eq!(
            resolve(Some(&webkit), None),
            Some(root.join("bundle/webkit/mellow-webkit"))
        );
        assert_eq!(resolve(Some(&webkit), explicit.clone()), explicit);
        Choices::update(root, false)?;
        assert_eq!(launch()?.saved, Choices::default());
        assert_eq!(fs::metadata(root.join(FILE))?.mode() & 0o077, 0);
        // A data folder from a build with two Chromium engines still opens.
        for (before, after) in [
            ("chromium-ubo\n", "webkit chromium-ubo\n"),
            ("webkit chromium-ubo\n", "webkit chromium-ubo\n"),
        ] {
            fs::write(root.join(FILE), before)?;
            Choices::update(root, true)?;
            assert_eq!(fs::read_to_string(root.join(FILE))?, after);
            assert!(!Choices::update(root, false)?.webkit);
            assert_eq!(fs::read_to_string(root.join(FILE))?, "chromium-ubo\n");
        }
        Ok(())
    }

    #[test]
    fn a_profile_cannot_supply_a_program_or_change_a_link_target() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path();
        let file = dir.join(FILE);
        let target = dir.join("elsewhere");
        fs::write(&target, b"webkit\n")?;
        symlink(&target, &file)?;
        assert!(Choices::from_dir(dir).is_err());
        assert!(Choices::update(dir, true).is_err());
        assert_eq!(fs::read(&target)?, b"webkit\n");
        fs::remove_file(&file)?;
        for bad in [
            "",
            "/tmp/helper",
            "webkit\nextra\n",
            "chromium-ubo\n--no-helper",
            "unknown",
        ] {
            fs::write(&file, bad)?;
            assert!(Choices::from_dir(dir).is_err());
        }
        fs::write(&file, b"webkit\n")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666))?;
        assert!(Choices::from_dir(dir).is_err());
        Ok(())
    }
}
