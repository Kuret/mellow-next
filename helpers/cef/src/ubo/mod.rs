//! A dedicated opt-in binary. It cannot run as the normal browser helper,
//! a probe, an external link preview or an incognito profile.
use super::*;
use std::path::Path;
use std::sync::OnceLock;

mod canary;
pub(super) mod links;
mod package;
mod panel;
mod renderer;
pub(super) use panel::Layer;
mod status;
pub(super) use canary::check_ready;
pub(super) use status::Status;

static PATH: OnceLock<String> = OnceLock::new();
static API: OnceLock<status::Api> = OnceLock::new();

fn status(browser: &Browser) -> Option<Status> {
    API.get()?.status(browser)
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

pub(super) fn activate() -> Result<()> {
    let protocol = format!("{}-ubo", mellow_surface::WEB_PROTOCOL);
    let mode = env::var("MELLOW_MODE")?;
    let profile = mode == protocol && env::var("MELLOW_PROFILE").as_deref() == Ok("1");
    // A linked comparison has a single view, no external store and no
    // inspector. It cannot attach to or send input to an ordinary profile.
    let comparison = mode == format!("{protocol}-compare")
        && ["MELLOW_PROFILE", "MELLOW_SITES", "MELLOW_INSPECTABLE"]
            .iter()
            .all(|key| env::var_os(key).is_none());
    ensure!(
        (profile || comparison) && env::var_os("MELLOW_PROBE").is_none(),
        "Start the experimental Chromium helper from Mellow Next."
    );
    let root = env::current_exe()?.with_file_name("mellow-ublock");
    let path = root.to_str().context("Expected a UTF-8 extension path.")?;
    ensure!(
        !path.contains(','),
        "The extension path can’t contain a comma."
    );
    package::check(&root)?;
    let api =
        status::Api::load().context("Use the patched CEF build with uBlock Origin support.")?;
    API.set(api)
        .map_err(|_| anyhow::anyhow!("The Chromium tab API is already loaded."))?;
    PATH.set(path.to_owned())
        .map_err(|_| anyhow::anyhow!("The extension is already loaded."))
}

pub(super) fn configure(kind: Option<&CefString>, line: Option<&mut CommandLine>) {
    if kind.is_some_and(|kind| !kind.to_string().is_empty()) {
        return;
    }
    if let (Some(path), Some(line)) = (PATH.get(), line) {
        line.append_switch(Some(&CefString::from("mellow-ublock")));
        line.append_switch_with_value(
            Some(&CefString::from("load-extension")),
            Some(&CefString::from(path.as_str())),
        );
    }
}

pub(super) fn profile(home: &str, store: Option<String>) -> Result<String> {
    if let Some(store) = store {
        return Ok(store);
    }
    // Chromium does not load unpacked extensions in an off-the-record
    // context. Use the host's private, disposable process directory instead.
    let path = Path::new(home).join("ephemeral");
    ensure!(
        path.is_absolute(),
        "Expected an absolute working directory."
    );
    std::fs::create_dir(&path)?;
    Ok(path.to_string_lossy().into_owned())
}
