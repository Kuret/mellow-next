//! Device-only Linux engine choices. Local and paired profiles can share one
//! installation. Freeze the helper paths for the entire browser process so
//! changing a setting cannot move an open tab to a different Chromium profile.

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Helper {
    WebKit,
    ChromiumUbo,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Choices {
    webkit: bool,
    chromium_ubo: bool,
}

impl Choices {
    pub fn enabled(self, helper: Helper) -> bool {
        match helper {
            Helper::WebKit => self.webkit,
            Helper::ChromiumUbo => self.chromium_ubo,
        }
    }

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
        let (webkit, chromium_ubo) = match bytes.as_slice() {
            b"default\n" => (false, false),
            b"webkit\n" => (true, false),
            b"chromium-ubo\n" => (false, true),
            b"webkit chromium-ubo\n" => (true, true),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        Ok(Self {
            webkit,
            chromium_ubo,
        })
    }

    fn save(self, dir: &Path) -> io::Result<()> {
        let record = match (self.webkit, self.chromium_ubo) {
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
}

const FILE: &str = "linux-engines";

struct Launch {
    dir: PathBuf,
    bundle: PathBuf,
    saved: Choices,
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

impl Helper {
    fn bundled(self, dir: &Path) -> PathBuf {
        dir.join(match self {
            Self::WebKit => "webkit/mellow-webkit",
            Self::ChromiumUbo => "cef-ubo/mellowcef",
        })
    }

    fn override_path(self) -> Option<PathBuf> {
        env::var_os(match self {
            Self::WebKit => "MELLOW_WEBKIT",
            Self::ChromiumUbo => "MELLOW_CEF_UBO",
        })
        .map(PathBuf::from)
    }

    pub fn overridden(self) -> bool {
        self.override_path().is_some()
    }

    pub(super) fn requested(self) -> Option<PathBuf> {
        // Keep the requested Chromium path even if it is missing. A broken
        // uBO installation must never fall back to another blocker or profile.
        self.resolve(LAUNCH.get(), self.override_path())
    }

    fn resolve(self, launch: Option<&Launch>, explicit: Option<PathBuf>) -> Option<PathBuf> {
        explicit.or_else(|| {
            let launch = launch?;
            launch
                .saved
                .enabled(self)
                .then(|| self.bundled(&launch.bundle))
        })
    }

    pub fn requested_at_start(self) -> bool {
        self.requested().is_some()
    }

    pub fn active(self) -> bool {
        match self {
            Self::WebKit => super::webkit_helper().is_some(),
            Self::ChromiumUbo => self.requested().is_some_and(|p| Self::ubo_available(&p)),
        }
    }

    fn ubo_available(path: &Path) -> bool {
        path.is_absolute()
            && path.is_file()
            && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
            && path
                .parent()
                .is_some_and(|dir| dir.join("mellow-ublock/manifest.json").is_file())
    }

    /// May start the bundled WebKit helper. Run on a worker thread only in
    /// response to a request to enable the option, never on a menu repaint.
    pub fn available(self) -> bool {
        let Ok(launch) = launch() else { return false };
        let binary = self.bundled(&launch.bundle);
        match self {
            Self::WebKit => super::probe_webkit(&binary),
            Self::ChromiumUbo => Self::ubo_available(&binary),
        }
    }

    pub fn save(self, enabled: bool) -> io::Result<Choices> {
        self.update(&launch()?.dir, enabled)
    }

    fn update(self, dir: &Path, enabled: bool) -> io::Result<Choices> {
        let mut choices = Choices::from_dir(dir)?;
        match self {
            Self::WebKit => choices.webkit = enabled,
            Self::ChromiumUbo => choices.chromium_ubo = enabled,
        }
        choices.save(dir)?;
        Ok(choices)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use Helper::{ChromiumUbo, WebKit};
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn changing_one_engine_keeps_the_other_choice_until_restart() -> anyhow::Result<()> {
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
        assert_eq!(WebKit.resolve(None, explicit.clone()), explicit);
        assert!(WebKit.resolve(None, None).is_none());
        WebKit.update(root, true)?;
        assert_eq!(WebKit.resolve(Some(&initial), None), None);
        let webkit_only = launch()?;
        assert_eq!(
            WebKit.resolve(Some(&webkit_only), None),
            Some(root.join("bundle/webkit/mellow-webkit"))
        );
        assert!(!webkit_only.saved.enabled(ChromiumUbo));
        ChromiumUbo.update(root, true)?;
        let both = launch()?;
        assert!(both.saved.enabled(WebKit));
        assert!(both.saved.enabled(ChromiumUbo));
        assert_eq!(WebKit.resolve(Some(&both), explicit.clone()), explicit);
        assert_eq!(ChromiumUbo.resolve(Some(&both), explicit.clone()), explicit);
        // Missing uBO files must keep Chromium on the requested path. A
        // fallback here would reopen the standard cookie store for this URL.
        let missing = ChromiumUbo.resolve(Some(&both), None).unwrap();
        assert_eq!(missing, root.join("bundle/cef-ubo/mellowcef"));
        assert!(!Helper::ubo_available(&missing));
        WebKit.update(root, false)?;
        let ubo_only = launch()?;
        assert!(!ubo_only.saved.enabled(WebKit));
        assert!(ubo_only.saved.enabled(ChromiumUbo));
        ChromiumUbo.update(root, false)?;
        assert_eq!(launch()?.saved, Choices::default());
        assert_eq!(fs::metadata(root.join(FILE))?.mode() & 0o077, 0);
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
        assert!(ChromiumUbo.update(dir, true).is_err());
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

    #[test]
    fn ubo_requires_an_executable_with_a_manifest() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let binary = ChromiumUbo.bundled(home.path());
        let extension = binary.parent().unwrap().join("mellow-ublock");
        fs::create_dir_all(&extension)?;
        fs::write(&binary, "")?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        assert!(!Helper::ubo_available(&binary));
        fs::write(extension.join("manifest.json"), "{}")?;
        assert!(Helper::ubo_available(&binary));
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o600))?;
        assert!(!Helper::ubo_available(&binary));
        Ok(())
    }
}
