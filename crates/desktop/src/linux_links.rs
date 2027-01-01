//! List the extracted browser in the user's application menu. Only the
//! desktop may select a default. In particular, never touch mimeapps.list.
use rustix::{
    fs::{Mode, OFlags, open},
    process::geteuid,
};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const ENTRY: &str = "applications/app.mellownext.desktop";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Options {
    pub webkit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Available(Options),
    Registered(Options),
    Conflict,
    Unavailable,
}

struct Registration {
    entry: PathBuf,
    root: String,
    options: Options,
    other_entries: Vec<PathBuf>,
}

fn data_home(data: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    data.filter(|p| p.is_absolute()).or_else(|| {
        home.filter(|p| p.is_absolute())
            .map(|p| p.join(".local/share"))
    })
}

fn executable(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
}

impl Registration {
    fn new(data: &Path, root: &Path, options: Options) -> Option<Self> {
        if !root.is_absolute() || !data.is_absolute() {
            return None;
        }
        let root = root.to_str()?;
        // A percent in the executable is ambiguous even when escaped on
        // some GIO versions. The Exec spec disallows '=' in the path.
        if root.contains(['%', '=']) || root.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            entry: data.join(ENTRY),
            root: root.into(),
            options,
            other_entries: Vec::new(),
        })
    }

    fn current() -> Option<Self> {
        let data = data_home(
            env::var_os("XDG_DATA_HOME").map(PathBuf::from),
            env::home_dir(),
        )?;
        let exe = env::current_exe().ok()?;
        let root = exe.parent()?;
        if !executable(&root.join("Mellow-Next"))
            || !["cef-ubo", "cef"]
                .map(|dir| executable(&root.join(dir).join("mellowcef")))
                .contains(&true)
            || !root.join("mellow-next.svg").is_file()
        {
            return None;
        }
        let options = Options {
            webkit: env::var_os("MELLOW_WEBKIT")
                .is_some_and(|path| Path::new(&path) == root.join("webkit/mellow-webkit")),
        };
        let mut registration = Self::new(&data, root, options)?;
        let search = env::var_os("XDG_DATA_DIRS")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        registration.other_entries = env::split_paths(&search)
            .filter(|dir| dir.is_absolute() && *dir != data)
            .map(|dir| dir.join(ENTRY))
            .collect();
        Some(registration)
    }

    fn listing(&self, options: Options) -> String {
        self.entry_text(options, "")
    }

    fn entry_text(&self, options: Options, former: &str) -> String {
        // freedesktop.org decodes string escapes before unquoting Exec.
        // Keep the single URL field outside quotes and outside the command.
        let mut executable = String::new();
        for c in self.root.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                executable.push('\\');
            }
            executable.push(c);
        }
        let exec = executable.replace('\\', "\\\\");
        let icon = self.root.replace('\\', "\\\\");
        let webkit = if options.webkit { " --webkit" } else { "" };
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Mellow Next\n\
             Exec=\"{exec}/Mellow-Next\"{former}{webkit} --desktop-link %u\n\
             Icon={icon}/mellow-next.svg\n\
             Terminal=false\n\
             Categories=Network;WebBrowser;\n\
             MimeType=x-scheme-handler/http;x-scheme-handler/https;\n\
             StartupWMClass=app.mellownext\n"
        )
    }

    fn applications(&self) -> &Path {
        self.entry.parent().unwrap()
    }

    // A user entry shadows a system entry of the same ID. An existing
    // default could then invoke this preview without the user choosing it.
    fn available(&self) -> io::Result<State> {
        for entry in &self.other_entries {
            if entry.try_exists()? {
                return Ok(State::Conflict);
            }
        }
        Ok(State::Available(self.options))
    }

    fn state(&self) -> io::Result<State> {
        match self.applications().symlink_metadata() {
            Ok(m) if !m.is_dir() || m.uid() != geteuid().as_raw() || m.mode() & 0o022 != 0 => {
                return Ok(State::Conflict);
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.available();
            }
            Err(e) => return Err(e),
        }
        let meta = match self.entry.symlink_metadata() {
            Ok(m) if m.is_file() && m.uid() == geteuid().as_raw() && m.nlink() == 1 => m,
            Ok(_) => return Ok(State::Conflict),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return self.available();
            }
            Err(e) => return Err(e),
        };
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = fs::File::from(open(&self.entry, flags, Mode::empty())?);
        let actual = file.metadata()?;
        if meta.dev() != actual.dev() || meta.ino() != actual.ino() || actual.nlink() != 1 {
            return Ok(State::Conflict);
        }
        let mut data = Vec::new();
        file.take(64 * 1024).read_to_end(&mut data)?;
        // A launch with different engine options can still remove its own
        // listing. Leave another copy or a hand-edited entry untouched.
        // Earlier builds could add a Chromium option the launcher now ignores.
        for former in ["", " --chromium-ubo"] {
            for webkit in [false, true] {
                let options = Options { webkit };
                if data == self.entry_text(options, former).as_bytes() {
                    return Ok(State::Registered(options));
                }
            }
        }
        Ok(State::Conflict)
    }

    fn change(&self, enable: bool) -> io::Result<State> {
        match (enable, self.state()?) {
            (true, State::Available(_)) => {
                fs::DirBuilder::new()
                    .mode(0o700)
                    .recursive(true)
                    .create(self.applications())?;
                if !matches!(self.state()?, State::Available(_)) {
                    return self.state();
                }
                let mut file = tempfile::NamedTempFile::new_in(self.applications())?;
                file.write_all(self.listing(self.options).as_bytes())?;
                file.as_file().sync_all()?;
                file.persist_noclobber(&self.entry)?;
            }
            (false, State::Registered(_)) => fs::remove_file(&self.entry)?,
            (_, state) => return Ok(state),
        }
        self.state()
    }
}

pub fn state() -> State {
    Registration::current()
        .and_then(|registration| registration.state().ok())
        .unwrap_or(State::Unavailable)
}

pub fn change(enable: bool) -> io::Result<State> {
    let registration = Registration::current().ok_or(io::ErrorKind::InvalidInput)?;
    let result = registration.change(enable)?;
    if matches!(
        (enable, result),
        (true, State::Registered(_)) | (false, State::Available(_))
    ) {
        // This cache is optional. Desktops may maintain it themselves.
        // Update just the per-user directory, off the window thread.
        let _ = std::thread::Builder::new()
            .name("desktop-cache".into())
            .spawn(move || {
                let _ = Command::new("/usr/bin/update-desktop-database")
                    .env_clear()
                    .arg("-q")
                    .arg(registration.applications())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const STOCK: Options = Options { webkit: false };

    #[test]
    fn data_home_obeys_the_xdg_base_directory_rules() {
        let home = PathBuf::from("/home/test");
        let fallback = home.join(".local/share");
        for data in [None, Some(PathBuf::new()), Some("other/data".into())] {
            assert_eq!(data_home(data, Some(home.clone())), Some(fallback.clone()));
        }
        let custom = PathBuf::from("/opt/test user/data");
        assert_eq!(data_home(Some(custom.clone()), None), Some(custom));
        assert_eq!(data_home(None, None), None);
    }

    #[test]
    fn registration_owns_only_this_copy_and_leaves_defaults_alone() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let root = Path::new("/test/Mellow Next");
        let item = Registration::new(data.path(), root, STOCK).unwrap();
        let other = Registration::new(data.path(), Path::new("/test/other"), STOCK).unwrap();
        let defaults = item.applications().join("mimeapps.list");
        assert_eq!(item.state()?, State::Available(STOCK));
        assert!(!item.applications().exists());
        fs::create_dir(item.applications())?;
        fs::set_permissions(item.applications(), fs::Permissions::from_mode(0o700))?;
        fs::write(
            &defaults,
            "[Default Applications]\nx-scheme-handler/https=other.desktop;\n",
        )?;
        let saved = fs::read(&defaults)?;
        for former in ["", " --chromium-ubo"] {
            for webkit in [false, true] {
                let options = Options { webkit };
                let variant = Registration::new(data.path(), root, options).unwrap();
                assert_eq!(variant.change(true)?, State::Registered(options));
                assert!(!fs::read_to_string(&item.entry)?.contains("--chromium-ubo"));
                fs::write(&item.entry, item.entry_text(options, former))?;
                let data = fs::read_to_string(&item.entry)?;
                assert_eq!(data.matches("%u").count(), 1);
                assert!(data.contains("MimeType=x-scheme-handler/http;x-scheme-handler/https;\n"));
                assert_eq!(data.contains(" --webkit"), webkit);
                assert_eq!(item.change(true)?, State::Registered(options));
                assert_eq!(other.change(true)?, State::Conflict);
                assert_eq!(other.change(false)?, State::Conflict);
                assert_eq!(fs::read_to_string(&item.entry)?, data);
                assert_eq!(item.change(false)?, State::Available(STOCK));
                assert!(!item.entry.exists());
                assert_eq!(fs::read(&defaults)?, saved);
            }
        }
        Ok(())
    }

    #[test]
    fn registration_does_not_shadow_a_system_browser() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let mut item = Registration::new(home.path(), Path::new("/test"), STOCK).unwrap();
        let other = home.path().join("system.desktop");
        fs::write(&other, "Existing browser")?;
        item.other_entries.push(other);
        assert_eq!(item.change(true)?, State::Conflict);
        assert!(!item.applications().exists());
        Ok(())
    }

    #[test]
    fn changed_or_linked_entries_are_never_replaced_or_removed() -> io::Result<()> {
        let data = tempfile::tempdir()?;
        let item = Registration::new(data.path(), Path::new("/test"), STOCK).unwrap();
        let dir = data.path().join("other");
        fs::create_dir(&dir)?;
        symlink(&dir, item.applications())?;
        assert_eq!(item.change(true)?, State::Conflict);
        fs::remove_file(item.applications())?;
        assert_eq!(item.change(true)?, State::Registered(STOCK));
        let clone = dir.join("other.desktop");
        fs::rename(&item.entry, &clone)?;
        for link in [true, false] {
            if link {
                symlink(&clone, &item.entry)?;
            } else {
                fs::hard_link(&clone, &item.entry)?;
            }
            assert_eq!(item.change(true)?, State::Conflict);
            assert_eq!(item.change(false)?, State::Conflict);
            fs::remove_file(&item.entry)?;
        }
        fs::write(&item.entry, item.listing(STOCK) + "# custom entry\n")?;
        assert_eq!(item.change(true)?, State::Conflict);
        assert_eq!(item.change(false)?, State::Conflict);
        assert!(fs::read_to_string(&item.entry)?.contains("# custom entry"));
        assert_eq!(fs::read_to_string(&clone)?, item.listing(STOCK));
        Ok(())
    }

    #[test]
    fn executable_paths_cannot_add_fields_or_arguments() {
        let data = Path::new("/data");
        for root in [
            "/tmp/%u",
            "/tmp/file=name",
            "/tmp/two\nExec=another",
            "/abc\t",
            "relative",
        ] {
            assert!(Registration::new(data, Path::new(root), STOCK).is_none());
        }
        let item = Registration::new(data, Path::new(r#"/tmp/blue "$x"\`"#), STOCK).unwrap();
        let listing = item.listing(STOCK);
        assert!(
            listing.contains(r#"Exec="/tmp/blue \\"\\$x\\"\\\\\\`/Mellow-Next" --desktop-link %u"#),
            "{listing}"
        );
        assert!(listing.contains(r#"Icon=/tmp/blue "$x"\\`/mellow-next.svg"#));
    }

    #[test]
    fn a_real_desktop_launcher_passes_one_literal_url() -> io::Result<()> {
        if !Path::new("/usr/bin/gio").exists()
            || !Path::new("/usr/bin/desktop-file-validate").exists()
        {
            return Ok(());
        }
        let root = tempfile::tempdir()?;
        let app = root.path().join(r#"It’s a "$HOME" example \`test`"#);
        fs::create_dir(&app)?;
        let command = app.join("Mellow-Next");
        fs::write(&command, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n")?;
        fs::set_permissions(command, fs::Permissions::from_mode(0o700))?;
        let item = Registration::new(root.path(), &app, Options { webkit: true }).unwrap();
        item.change(true)?;
        assert!(
            Command::new("/usr/bin/desktop-file-validate")
                .arg(&item.entry)
                .status()?
                .success()
        );
        let url = "https://example.test/one%20two?item=1&more=%2B#here";
        let result = Command::new("/usr/bin/gio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", root.path())
            .current_dir(root.path())
            .arg("launch")
            .arg(&item.entry)
            .arg(url)
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            result.stdout,
            format!("--webkit\n--desktop-link\n{url}\n").as_bytes()
        );
        Ok(())
    }
}
