//! Optional, per-user registration for the portable Windows browser.
//! Only advertise HTTP and HTTPS. Windows owns the user's default choice.
use std::{
    io,
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::UI::{
    Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW},
    WindowsAndMessaging::SW_SHOWNORMAL,
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE},
    types::ToRegValue,
};

const APP: &str = "Mellow Next";
const CLASS: &str = "MellowNext.Preview";
const PROGRAM: &str = r"Software\Classes\MellowNext.Preview";
const BROWSER: &str = r"Software\Clients\StartMenuInternet\Mellow Next";
const REGISTERED: &str = r"Software\RegisteredApplications";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Available,
    Registered,
    Incomplete,
    Conflict,
    Unavailable,
}

struct Section {
    path: String,
    entries: Vec<(&'static str, String)>,
}

struct Registration(Vec<Section>);

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Registration {
    fn new(executable: &Path) -> Option<Self> {
        // The shell substitutes %1 in the registry command. Only accept an
        // unambiguous local path and always parse the single URL as data.
        let Component::Prefix(prefix) = executable.components().next()? else {
            return None;
        };
        let path = executable.to_str()?;
        if !matches!(prefix.kind(), Prefix::Disk(_))
            || !executable.is_absolute()
            || path.contains(['"', '%'])
            || path.chars().any(char::is_control)
        {
            return None;
        }
        let exe = format!("\"{path}\"");
        let icon = format!("{exe},0");
        let cap = format!(r"{BROWSER}\Capabilities");
        let mut sections = Vec::new();
        let mut add = |path: String, entries: &[(&'static str, &str)]| {
            sections.push(Section {
                path,
                entries: entries
                    .iter()
                    .map(|(key, value)| (*key, value.to_string()))
                    .collect(),
            });
        };
        // Include intermediate keys so unexpected verbs or DelegateExecute
        // entries stop registration. Never take over an existing handler.
        add(
            PROGRAM.into(),
            &[("", "Mellow Next web link"), ("URL Protocol", "")],
        );
        add(format!(r"{PROGRAM}\DefaultIcon"), &[("", &icon)]);
        add(format!(r"{PROGRAM}\shell"), &[("", "open")]);
        add(format!(r"{PROGRAM}\shell\open"), &[]);
        add(
            format!(r"{PROGRAM}\shell\open\command"),
            &[("", &format!("{exe} --preview \"%1\""))],
        );
        add(BROWSER.into(), &[("", APP)]);
        add(format!(r"{BROWSER}\DefaultIcon"), &[("", &icon)]);
        add(format!(r"{BROWSER}\shell"), &[]);
        add(format!(r"{BROWSER}\shell\open"), &[]);
        add(format!(r"{BROWSER}\shell\open\command"), &[("", &exe)]);
        add(
            cap.clone(),
            &[
                ("ApplicationName", APP),
                ("ApplicationIcon", &icon),
                (
                    "ApplicationDescription",
                    "Open web links in Mellow Next Preview.",
                ),
            ],
        );
        add(format!(r"{cap}\Startmenu"), &[("StartMenuInternet", APP)]);
        add(
            format!(r"{cap}\URLAssociations"),
            &[("http", CLASS), ("https", CLASS)],
        );
        // Publish this value last and remove it first.
        add(REGISTERED.into(), &[(APP, &cap)]);
        Some(Self(sections))
    }

    fn state(&self, user: &RegKey) -> io::Result<State> {
        let mut complete = true;
        let mut present = false;
        for section in &self.0 {
            let Some(key) = optional(user.open_subkey(&section.path))? else {
                complete = false;
                continue;
            };
            if section.path != REGISTERED {
                present = true;
                for child in key.enum_keys() {
                    let path = format!("{}\\{}", section.path, child?);
                    if !self.0.iter().any(|s| s.path.eq_ignore_ascii_case(&path)) {
                        return Ok(State::Conflict);
                    }
                }
                for entry in key.enum_values() {
                    let (name, _) = entry?;
                    if !section
                        .entries
                        .iter()
                        .any(|(n, _)| n.eq_ignore_ascii_case(&name))
                    {
                        return Ok(State::Conflict);
                    }
                }
            }
            for (name, value) in &section.entries {
                match optional(key.get_raw_value(name))? {
                    Some(found) if found != value.to_reg_value() => return Ok(State::Conflict),
                    Some(_) => present = true,
                    None => complete = false,
                }
            }
        }
        Ok(if complete {
            State::Registered
        } else if present {
            State::Incomplete
        } else {
            State::Available
        })
    }

    fn change(&self, user: &RegKey, enable: bool) -> io::Result<()> {
        if self.state(user)? == State::Conflict {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        for step in 0..self.0.len() {
            let index = if enable {
                step
            } else {
                self.0.len() - 1 - step
            };
            let section = &self.0[index];
            let key = if enable {
                user.create_subkey(&section.path)?.0
            } else if let Some(key) =
                optional(user.open_subkey_with_flags(&section.path, KEY_READ | KEY_SET_VALUE))?
            {
                key
            } else {
                continue;
            };
            for (name, value) in &section.entries {
                match optional(key.get_raw_value(name))? {
                    Some(found) if found != value.to_reg_value() => {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    Some(_) if !enable => key.delete_value(name)?,
                    None if enable => key.set_value(name, value)?,
                    _ => {}
                }
            }
            if !enable && section.path != REGISTERED {
                let info = key.query_info()?;
                if info.values == 0 && info.sub_keys == 0 {
                    drop(key);
                    user.delete_subkey(&section.path)?;
                }
            }
        }
        Ok(())
    }
}

fn current() -> Option<Registration> {
    let path = std::env::current_exe().ok()?;
    let dir = path.parent()?;
    let complete = |name: &str| {
        ["mellowcef.exe", "mellowcef.dll"]
            .iter()
            .all(|file| dir.join(name).join(file).is_file())
    };
    if !complete("cef-ubo") && !complete("cef") {
        return None;
    }
    Registration::new(&path)
}

pub fn state() -> State {
    current()
        .and_then(|registration| registration.state(&RegKey::predef(HKEY_CURRENT_USER)).ok())
        .unwrap_or(State::Unavailable)
}

pub fn change(enable: bool) -> io::Result<State> {
    let registration = current().ok_or(io::ErrorKind::InvalidInput)?;
    let user = RegKey::predef(HKEY_CURRENT_USER);
    registration.change(&user, enable)?;
    // SAFETY: ASSOCCHANGED carries no item pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
    registration.state(&user)
}

pub fn open_settings() -> bool {
    // SAFETY: Fixed, terminated strings. The settings URI identifies this
    // app's HKCU entry. No link, registry text or shell arguments are used.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            windows_sys::w!("open"),
            windows_sys::w!("ms-settings:defaultapps?registeredAppUser=Mellow%20Next"),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    (result as isize) > 32
}
#[cfg(test)]
mod tests {
    use super::*;
    use winreg::enums::{KEY_ALL_ACCESS, REG_CREATED_NEW_KEY};

    const EXE: &str = r"C:\Bürǵ\Browser builds\Mellow Next\mellow-desktop.exe";

    #[test]
    fn only_a_local_unambiguous_program_can_register() {
        for path in [
            r"\\server\share\mellow.exe",
            r"Mellow Next\mellow.exe",
            r"C:\Installs\%1\mellow.exe",
            "C:\\\"test\"\\mellow.exe",
            "C:\\first\nsecond\\mellow.exe",
        ] {
            assert!(Registration::new(Path::new(path)).is_none());
        }
    }

    fn isolated(test: impl FnOnce(&RegKey, &Registration) + std::panic::UnwindSafe) {
        // This temporary root never overlaps any real association keys.
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!(r"Software\MellowNext.Tests.{}", mellow_model::Id::new_v4());
        let (key, created) = user.create_subkey(&path).unwrap();
        assert_eq!(created, REG_CREATED_NEW_KEY);
        let spec = Registration::new(Path::new(EXE)).unwrap();
        let result = std::panic::catch_unwind(|| test(&key, &spec));
        drop(key);
        user.delete_subkey_all(path).unwrap();
        if let Err(failure) = result {
            std::panic::resume_unwind(failure)
        }
    }

    #[test]
    fn advertises_http_and_https_without_assigning_defaults() {
        isolated(|user, spec| {
            let registered = user.create_subkey(REGISTERED).unwrap().0;
            registered.set_value("Example", &"other").unwrap();
            assert_eq!(spec.state(user).unwrap(), State::Available);
            for _ in 0..2 {
                spec.change(user, true).unwrap();
                assert_eq!(spec.state(user).unwrap(), State::Registered);
                let cap: String = registered.get_value(APP).unwrap();
                let links = user.open_subkey(format!(r"{cap}\URLAssociations")).unwrap();
                assert_eq!(links.query_info().unwrap().values, 2);
                for name in ["http", "https"] {
                    assert_eq!(links.get_value::<String, _>(name).unwrap(), CLASS);
                }
                let command = user
                    .open_subkey(format!(r"{PROGRAM}\shell\open\command"))
                    .unwrap();
                assert_eq!(
                    command.get_value::<String, _>("").unwrap(),
                    format!("\"{EXE}\" --preview \"%1\"")
                );
                assert!(user.open_subkey(r"Software\Classes\http").is_err());
                assert!(user.open_subkey(r"Software\Microsoft").is_err());
            }
            spec.change(user, false).unwrap();
            assert_eq!(spec.state(user).unwrap(), State::Available);
            assert!(user.open_subkey(PROGRAM).is_err());
            assert!(user.open_subkey(BROWSER).is_err());
            assert_eq!(
                registered.get_value::<String, _>("Example").unwrap(),
                "other"
            );
            spec.change(user, false).unwrap();
        });
    }

    #[test]
    fn another_installation_or_verb_cannot_be_overwritten_or_removed() {
        isolated(|user, spec| {
            spec.change(user, true).unwrap();
            let other = Registration::new(Path::new(r"D:\other.exe")).unwrap();
            assert_eq!(other.state(user).unwrap(), State::Conflict);
            assert!(other.change(user, false).is_err());
            assert!(other.change(user, true).is_err());
            assert_eq!(spec.state(user).unwrap(), State::Registered);
            let custom = format!(r"{PROGRAM}\shell\other");
            user.create_subkey(&custom).unwrap();
            assert_eq!(spec.state(user).unwrap(), State::Conflict);
            assert!(spec.change(user, false).is_err());
            assert!(user.open_subkey(&custom).is_ok());
        });
    }

    #[test]
    fn interrupted_registration_can_be_completed_or_removed() {
        isolated(|user, spec| {
            spec.change(user, true).unwrap();
            let registered = user
                .open_subkey_with_flags(REGISTERED, KEY_ALL_ACCESS)
                .unwrap();
            for finish in [true, false] {
                registered.delete_value(APP).unwrap();
                assert_eq!(spec.state(user).unwrap(), State::Incomplete);
                spec.change(user, finish).unwrap();
                let state = if finish {
                    State::Registered
                } else {
                    State::Available
                };
                assert_eq!(spec.state(user).unwrap(), state);
            }
        });
    }
}
