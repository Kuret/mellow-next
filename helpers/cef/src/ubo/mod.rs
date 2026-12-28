//! A dedicated opt-in binary. It cannot run as the normal browser helper,
//! a probe, an external link preview or an incognito profile.
use super::*;
use std::path::Path;
use std::sync::OnceLock;

mod canary;
mod package;
pub(super) use canary::check_ready;

static PATH: OnceLock<String> = OnceLock::new();

pub(super) fn activate() -> Result<()> {
    ensure!(
        env::var("MELLOW_MODE")? == format!("{}-ubo", mellow_surface::WEB_PROTOCOL)
            && env::var("MELLOW_PROFILE").as_deref() == Ok("1")
            && env::var_os("MELLOW_PROBE").is_none(),
        "Only regular browser profiles can use this experimental Chromium build."
    );
    let root = env::current_exe()?.with_file_name("mellow-ublock");
    let path = root.to_str().context("Expected a UTF-8 extension path.")?;
    ensure!(
        !path.contains(','),
        "The extension path can’t contain a comma."
    );
    package::check(&root)?;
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
