//! Local, per-generation host handles used by the desktop lab.
mod comparison;
mod pipe;
pub use comparison::ComparisonPort;

use anyhow::Result;
pub use mellow_model::Engine;
pub use mellow_surface::compare;
#[cfg(target_os = "windows")]
pub use mellow_surface::direct3d;
#[cfg(target_os = "linux")]
pub use mellow_surface::graphics;
pub use mellow_surface::{
    BlockerPanel, Button, DOWNLOAD_LIMIT, DialogEvent, DialogId, DialogKind, DialogReply,
    DownloadCommand, DownloadEvent, DownloadFailure, DownloadId, DownloadOffer, Edit, Frame, Input,
    InspectorCommand, InspectorEvent, MAX_TEXT, PageDialog, Pointer, Size, Surface, WebAction,
    WebEvent, download_name,
};
pub use mellow_surface::{
    CaptureCommand, CaptureEvent, CaptureId, CaptureRequest, Devices, capture_origin,
};
pub use mellow_surface::{MAX_UPLOAD_FILES, UPLOAD_LIMIT, UploadEvent, UploadId, UploadRequest};
pub use mellow_surface::{PageNode, PageRole, PageSemantics};
#[cfg(target_os = "linux")]
pub use pipe::browse_webkit;
use pipe::{Backend, PipeHost};
pub use pipe::{
    FileSelection, PreparedUpload, SiteData, UploadTarget, cleanup_temporary_profiles,
    wait_for_renderers,
};
use std::path::PathBuf;

pub trait Host: Send {
    fn web(&self, _action: WebAction) {}
    fn pulse(&self, _id: std::num::NonZeroU32, _document: bool) {}
    fn inspect(&self, _id: u32, _command: InspectorCommand) -> bool {
        false
    }
    fn can_request_capture(&self) -> bool {
        false
    }
    fn capture(&self, _command: CaptureCommand) -> bool {
        false
    }
    fn answer_dialog(&self, _reply: DialogReply) -> bool {
        false
    }
    fn upload_target(&self, _id: UploadId) -> Option<UploadTarget> {
        None
    }
    fn answer_upload(&self, _id: UploadId, _files: Option<PreparedUpload>) -> bool {
        false
    }
    fn download(&self, _command: DownloadCommand) -> bool {
        false
    }
    fn take_download(&self, _id: DownloadId) -> Result<std::fs::File> {
        anyhow::bail!("Downloads are unavailable here.")
    }
    fn can_inspect(&self) -> bool {
        false
    }
    /// A remote edit can arrive just before the shell drains renderer events.
    fn has_pending_edit(&self) -> bool {
        false
    }
    fn events(&self) -> Vec<WebEvent> {
        Vec::new()
    }
    fn send(&mut self, input: Input);
    fn take_frame(&self) -> Option<Frame>;
    fn take_surface(&self) -> Option<Surface> {
        self.take_frame().map(Surface::Pixels)
    }
    fn error(&self) -> Option<String>;
    fn frozen(&self) -> bool;
    fn freeze(&self, frozen: bool);
    /// Called only on a confirmed restart. Return true when the restart
    /// will use a new temporary profile because the entire helper hung.
    fn restart_stalled(&self) -> bool {
        false
    }
    fn stop(&self);
}

#[cfg(target_os = "linux")]
impl Host for mellow_wayland::Host {
    fn send(&mut self, input: Input) {
        self.send(input)
    }
    fn take_frame(&self) -> Option<Frame> {
        self.take_frame()
    }
    fn error(&self) -> Option<String> {
        self.error()
    }
    fn frozen(&self) -> bool {
        self.frozen()
    }
    fn freeze(&self, frozen: bool) {
        self.freeze(frozen)
    }
    fn stop(&self) {
        self.stop()
    }
}

/// Only synthetic test pages in a loopback-only process. This experiment
/// has no corresponding synced engine value or access to saved sites.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LadybirdFilter {
    Off,
    Native,
    Ublock,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    #[cfg(target_os = "linux")]
    LadybirdProbe(LadybirdFilter),
    Wayland(Engine),
    Offscreen {
        filtering: bool,
    },
}

pub fn launch(mode: Mode, binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
    match mode {
        #[cfg(target_os = "linux")]
        Mode::Wayland(engine) => Ok(Box::new(mellow_wayland::Host::launch(
            engine, binary, url, size,
        )?)),
        #[cfg(not(target_os = "linux"))]
        Mode::Wayland(_) => anyhow::bail!("Wayland is available only on Linux."),
        #[cfg(target_os = "linux")]
        Mode::LadybirdProbe(filter) => Ok(Box::new(PipeHost::launch(
            binary,
            url,
            size,
            Backend::LadybirdProbe(filter),
        )?)),
        Mode::Offscreen { filtering } => Ok(Box::new(PipeHost::launch(
            binary,
            url,
            size,
            Backend::Probe { filtering },
        )?)),
    }
}
pub fn browse(binary: PathBuf, url: String, size: Size, shield: bool) -> Result<Box<dyn Host>> {
    Ok(Box::new(PipeHost::launch(
        binary,
        url,
        size,
        Backend::Chromium {
            filtering: shield,
            ublock: false,
            inspector: false,
        },
    )?))
}
/// Allow Chromium to open its own detached DevTools window. Preview, protected
/// sessions and the lab use the default host without this capability.
pub fn browse_inspectable(
    binary: PathBuf,
    url: String,
    size: Size,
    shield: bool,
) -> Result<Box<dyn Host>> {
    Ok(Box::new(PipeHost::launch(
        binary,
        url,
        size,
        Backend::Chromium {
            filtering: shield,
            ublock: false,
            inspector: pipe::desktop_available(),
        },
    )?))
}
/// Only Mellow's chrome build speaks the typed control protocol.
pub fn browse_gecko(binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
    Ok(Box::new(PipeHost::launch(
        binary,
        url,
        size,
        Backend::Gecko { inspector: false },
    )?))
}
/// The in-tab Gecko toolbox never needs access to the user's display.
pub fn browse_gecko_inspectable(binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
    Ok(Box::new(PipeHost::launch(
        binary,
        url,
        size,
        Backend::Gecko { inspector: true },
    )?))
}

pub fn gecko_helper() -> Option<PathBuf> {
    use std::env;
    if let Some(configured) = env::var_os("MELLOW_GECKO") {
        return Some(configured.into());
    }
    let exe = env::current_exe().ok()?;
    let dir = exe.parent()?;
    #[cfg(target_os = "macos")]
    let helper = dir
        .parent()?
        .join("Helpers/Mellow Gecko.app/Contents/MacOS/firefox");
    #[cfg(not(target_os = "macos"))]
    let helper = dir
        .join("gecko")
        .join(format!("firefox{}", env::consts::EXE_SUFFIX));
    helper.is_file().then_some(helper)
}

/// Experimental build for ordinary tabs and disposable local comparisons.
pub fn ubo_helper() -> Option<PathBuf> {
    cfg!(target_os = "linux")
        .then(|| std::env::var_os("MELLOW_CEF_UBO"))
        .flatten()
        .map(PathBuf::from)
}

/// A fresh browser with the same blocker as the ordinary Chromium path.
/// Never fall back to another blocker if an explicit helper fails.
pub fn compare_chromium(url: String, size: Size) -> Result<Box<dyn Host>> {
    #[cfg(target_os = "linux")]
    if let Some(binary) = ubo_helper() {
        anyhow::ensure!(
            binary.is_absolute(),
            "The experimental Chromium helper path must be absolute."
        );
        return Ok(Box::new(PipeHost::launch(
            binary,
            url,
            size,
            Backend::Chromium {
                ublock: true,
                filtering: false,
                inspector: false,
            },
        )?));
    }
    let binary = cef_helper().ok_or_else(|| anyhow::anyhow!("The Chromium helper is missing."))?;
    browse(binary, url, size, true)
}

pub fn cef_helper() -> Option<PathBuf> {
    use std::env;
    if let Some(configured) = env::var_os("MELLOW_CEF_OSR") {
        return Some(configured.into());
    }
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    if let Some(dir) = env::current_exe()
        .ok()
        .as_deref()
        .and_then(|path| path.parent())
    {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let helper = dir
            .join("cef")
            .join(format!("mellowcef{}", env::consts::EXE_SUFFIX));
        #[cfg(target_os = "macos")]
        let helper = dir
            .parent()?
            .join("Helpers/mellowcef.app/Contents/MacOS/mellowcef");
        if helper.is_file() {
            return Some(helper);
        }
    }
    #[cfg(all(target_os = "linux", debug_assertions))]
    if let Some(debug) = env::current_exe().ok().and_then(|path| {
        path.parent()?
            .parent()
            .map(|p| p.join("cef/debug/mellowcef"))
    }) && debug.is_file()
    {
        return Some(debug);
    }
    None
}
