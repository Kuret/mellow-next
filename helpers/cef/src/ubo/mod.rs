//! Full uBlock Origin for pages that have a profile folder. Chromium can't
//! load it off the record, so Preview, protected Spaces that keep no site
//! data and the lab run this binary with the extension off. Those modes use
//! the built-in blocker and never open a saved profile.
use super::*;
use std::path::Path;
use std::{path::PathBuf, sync::OnceLock};

mod canary;
pub(super) mod links;
mod package;
mod panel;
mod renderer;
pub(super) use panel::Layer;
mod status;
pub(super) use canary::check_ready;
pub(super) use status::Status;

static API: OnceLock<status::Api> = OnceLock::new();

fn status(browser: &Browser) -> Option<Status> {
    API.get()?.status(browser)
}

/// Set once, before CEF starts, only for a mode that loads the extension.
pub(super) fn enabled() -> bool {
    edits::blocker::EXTENSION.get().is_some()
}

/// The verified background page is gone. Nothing may load without it.
pub(super) fn stopped() -> bool {
    enabled() && !live()
}

pub(super) fn live() -> bool {
    API.get().is_some_and(status::Api::live)
}

pub(super) struct Guard {
    tab: Status,
    checked: Instant,
    overlay: Option<panel::Panel>,
}

impl Guard {
    pub fn new(browser: &Browser, page: &State) -> Result<Self> {
        let tab =
            status(browser).context("Chromium couldn’t connect uBlock Origin to this tab.")?;
        let guard = Self {
            tab,
            checked: Instant::now(),
            overlay: None,
        };
        guard.report(page);
        Ok(guard)
    }

    fn report(&self, page: &State) {
        page.emit(WebEvent::Protection {
            enabled: self.tab.enabled,
            badge: self.tab.badge.clone(),
            panel: self.overlay.as_ref().map(|p| p.kind).unwrap_or_default(),
        });
    }

    pub fn check(&mut self, browser: &Browser, page: &State) -> bool {
        if !live() {
            return false;
        }
        if self.checked.elapsed() < Duration::from_millis(250) {
            return true;
        }
        let Some(tab) = status(browser) else {
            return false;
        };
        if self.tab.tab_id != tab.tab_id {
            return false;
        }
        if tab != self.tab {
            self.tab = tab;
            self.report(page);
        }
        self.checked = Instant::now();
        true
    }
}

/// Chromium allows exactly this folder. See ublock-origin.patch and, for an
/// app bundle, macos.patch. Both compare it with the path of this process.
fn package_folder(exe: &Path) -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        // Chromium resolves links in the folder, but not in its own path.
        ensure!(
            exe.canonicalize()? == exe,
            "Start the Chromium helper from a path without links."
        );
        let contents = exe.ancestors().nth(2).context("Expected an app bundle.")?;
        return Ok(contents.join("Resources/mellow-ublock"));
    }
    Ok(exe.with_file_name("mellow-ublock"))
}

pub(super) fn activate() -> Result<()> {
    let protocol = format!("{}-ubo", mellow_surface::WEB_PROTOCOL);
    let mode = env::var("MELLOW_MODE")?;
    let extension = mode.starts_with(&protocol);
    let profile = mode == protocol && env::var("MELLOW_PROFILE").as_deref() == Ok("1");
    // A linked comparison has a single view, no external store and no
    // inspector. It cannot attach to or send input to an ordinary profile.
    let comparison = mode == format!("{protocol}-compare")
        && ["MELLOW_PROFILE", "MELLOW_SITES", "MELLOW_INSPECTABLE"]
            .iter()
            .all(|key| env::var_os(key).is_none());
    ensure!(
        if extension {
            (profile || comparison) && env::var_os("MELLOW_PROBE").is_none()
        } else {
            ["MELLOW_SITES", "MELLOW_TEMPORARY_SITES"]
                .iter()
                .all(|key| env::var_os(key).is_none())
        },
        "Start the Chromium helper from Mellow Next."
    );
    let root = package_folder(&env::current_exe()?)?;
    let path = root.to_str().context("Expected a UTF-8 extension path.")?;
    ensure!(
        !path.contains(','),
        "The extension path can’t contain a comma."
    );
    package::check(&root)?;
    let api =
        status::Api::load().context("Use the patched CEF build with uBlock Origin support.")?;
    // A damaged package stops every mode, so a page that should have had
    // the extension can't be confused with one that never does.
    if !extension {
        return Ok(());
    }
    API.set(api)
        .map_err(|_| anyhow::anyhow!("The Chromium tab API is already loaded."))?;
    edits::blocker::EXTENSION
        .set(path.to_owned())
        .map_err(|_| anyhow::anyhow!("The extension is already loaded."))
}

pub(super) fn profile(home: &str, store: Option<String>) -> Result<String> {
    if let Some(store) = store {
        return Ok(store);
    }
    // Chromium does not load unpacked extensions in an off-the-record
    // context. Use a folder that the host deletes along with this session.
    if let Some(path) = env::var_os("MELLOW_TEMPORARY_SITES") {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute() && std::fs::read_dir(&path)?.next().is_none(),
            "Expected an empty folder for the temporary site data."
        );
        return Ok(path.to_str().context("Expected a UTF-8 path.")?.to_owned());
    }
    let path = Path::new(home).join("ephemeral");
    ensure!(
        path.is_absolute(),
        "Expected an absolute working directory."
    );
    std::fs::create_dir(&path)?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[test]
    fn a_mac_app_keeps_the_extension_in_its_resources() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let exe = root.join("mellowcef.app/Contents/MacOS/mellowcef");
        std::fs::create_dir_all(exe.parent().unwrap())?;
        std::fs::write(&exe, "")?;
        assert_eq!(
            package_folder(&exe)?,
            root.join("mellowcef.app/Contents/Resources/mellow-ublock")
        );
        // Chromium would compare the folder with this other spelling.
        std::os::unix::fs::symlink(root.join("mellowcef.app"), root.join("link.app"))?;
        assert!(package_folder(&root.join("link.app/Contents/MacOS/mellowcef")).is_err());
        Ok(())
    }
}
