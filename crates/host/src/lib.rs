//! Local, per-generation host handles used by the desktop lab.
#[cfg(any(windows, target_os = "linux"))]
pub mod acceleration;
mod comparison;
#[cfg(feature = "ladybird-guide")]
pub mod guide;
#[cfg(target_os = "linux")]
pub mod optional;
mod pipe;
#[cfg(target_os = "linux")]
pub use pipe::rules::compile_webkit_ahead;
#[doc(hidden)]
pub use pipe::rules::test_resources;
pub use pipe::rules::{
    RulesFallback, WebKitRules, install_rules, refuse_webkit_rules, rules_generation, rules_paths,
    set_ordinary_rules, webkit_rules,
};
pub use pipe::{PasswordProcess, trusted_program};
mod scheme;
pub use comparison::ComparisonPort;

use anyhow::Result;
pub use mellow_model::Engine;
#[cfg(target_os = "windows")]
pub use mellow_surface::direct3d;
#[cfg(target_os = "linux")]
pub use mellow_surface::graphics;
pub use mellow_surface::{
    BlockerPanel, Button, DOWNLOAD_LIMIT, DialogEvent, DialogId, DialogKind, DialogReply,
    DownloadCommand, DownloadEvent, DownloadFailure, DownloadId, DownloadOffer, Edit, Frame, Input,
    InspectorCommand, InspectorEvent, MAX_TEXT, PageDialog, Pointer, Size, Step, Surface,
    WebAction, WebEvent, download_name,
};
pub use mellow_surface::{
    CaptureCommand, CaptureEvent, CaptureId, CaptureRequest, Devices, capture_origin,
};
pub use mellow_surface::{ColorScheme, compare, forms};
pub use mellow_surface::{MAX_UPLOAD_FILES, UPLOAD_LIMIT, UploadEvent, UploadId, UploadRequest};
pub use mellow_surface::{PageNode, PageRole, PageSemantics};
#[cfg(target_os = "linux")]
pub use pipe::browse_webkit;
#[cfg(windows)]
pub use pipe::texture_probe;
use pipe::{Backend, PipeHost};
pub use pipe::{
    FileSelection, PreparedUpload, RendererStatus, SiteData, UploadTarget,
    cleanup_temporary_profiles, keep_temporary_sites_in, wait_for_renderers,
};
pub use scheme::{color_scheme, forced_color_scheme, set_color_scheme};
use std::path::PathBuf;

/// Progress of the per-view handshake, without recording an address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpeningStatus {
    Queued,
    WaitingForHelper,
    Prepared,
    Dispatched,
}

pub trait Host: Send {
    /// True if the engine could not verify any usable rules before opening.
    fn rules_unusable(&self) -> bool {
        false
    }
    /// Most recent recovery attempt, including a successful fallback.
    fn rules_fallback(&self) -> Option<RulesFallback> {
        None
    }
    /// Tell the owning window when frames or events arrive. Callers must
    /// drain pending output after subscribing and keep a fallback timer.
    fn wake_on_output(&self, _wake: &std::task::Waker) -> bool {
        false
    }
    /// A snapshot for diagnostics only. A dispatch can race the caller.
    fn opening_status(&self) -> Option<OpeningStatus> {
        None
    }
    /// The engine that actually owns the view, including a confirmed escape.
    fn engine(&self) -> Option<Engine> {
        None
    }
    /// True only for the disposable, one-page Chromium session.
    fn unfiltered_once(&self) -> bool {
        false
    }
    fn web(&self, _action: WebAction) {}
    /// Only a regular Ladybird view with the runtime's bound-write protocol.
    fn ladybird_fill(&self) -> bool {
        false
    }
    fn forms(&self, _command: forms::Command) -> bool {
        false
    }
    fn form_events(&self) -> Vec<forms::Event> {
        Vec::new()
    }
    fn sign_in(&self, _field: std::num::NonZeroU32, _action: WebAction) -> bool {
        false
    }
    /// Input for the page that gave this answer. It is dropped, and reported,
    /// if that page is no longer there.
    fn bound(&self, _answer: std::num::NonZeroU32, _steps: Vec<Step>) {}
    fn pulse(&self, _id: std::num::NonZeroU32, _document: bool) {}
    fn inspect(&self, _id: u32, _command: InspectorCommand) -> bool {
        false
    }
    /// One asynchronous OS observation on the local engine check's first document.
    fn renderer_status(&self) -> Option<RendererStatus> {
        Some(RendererStatus::Unsupported)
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
    /// True only when this view uses the Space's saved engine profile.
    fn uses_saved_site_data(&self) -> bool {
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
            Backend::LadybirdProbe {
                filter,
                linked: false,
            },
        )?)),
        Mode::Offscreen { filtering } => Ok(Box::new(PipeHost::launch(
            binary,
            url,
            size,
            Backend::Probe { filtering },
        )?)),
    }
}
/// Only the offline site launcher sets a matching entry address. The
/// bundled guide and the fixed comparison fixture never opt into typing.
#[cfg(target_os = "linux")]
pub fn standalone_ladybird_site(url: &str) -> bool {
    cfg!(feature = "ladybird-comparison")
        && std::env::var("MELLOW_STATIC_ENTRY").as_deref() == Ok(url)
}

/// The snapshot can only join a disposable comparison against the lab's
/// fixed local page. The helper independently verifies the URL and refuses
/// to run when any non-loopback interface is present.
#[cfg(all(target_os = "linux", feature = "ladybird-comparison"))]
pub fn ladybird_fixture(url: &str) -> Option<PathBuf> {
    let port = url
        .strip_prefix("http://127.0.0.1:")?
        .strip_suffix("/case/compare")?;
    let number = port.parse::<std::num::NonZeroU16>().ok()?;
    if number.to_string() != port || mellow_surface::validate(url).is_err() {
        return None;
    }
    let binary = PathBuf::from(std::env::var_os("MELLOW_LADYBIRD")?);
    (binary.is_absolute() && binary.is_file()).then_some(binary)
}

#[cfg(all(target_os = "linux", feature = "ladybird-comparison"))]
pub fn compare_ladybird(url: String, size: Size) -> Result<Box<dyn Host>> {
    let binary = ladybird_fixture(&url)
        .ok_or_else(|| anyhow::anyhow!("Ladybird requires a local test page."))?;
    Ok(Box::new(PipeHost::launch(
        binary,
        url,
        size,
        Backend::LadybirdProbe {
            filter: LadybirdFilter::Native,
            linked: true,
        },
    )?))
}

/// The packaged Windows browser and its adapter move with the Mellow folder.
pub fn ladybird_browser_helper() -> Option<PathBuf> {
    #[cfg(all(feature = "windows-ladybird", target_os = "linux"))]
    {
        let binary = PathBuf::from(std::env::var_os("MELLOW_LADYBIRD_BROWSER")?);
        (binary.is_absolute() && binary.is_file()).then_some(binary)
    }
    #[cfg(all(feature = "windows-ladybird", windows))]
    {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        let binary = dir.join("mellow-ladybird-browser.exe");
        (binary.is_file() && dir.join("ladybird/bin/ladybird.exe").is_file()).then_some(binary)
    }
    #[cfg(not(all(feature = "windows-ladybird", any(windows, target_os = "linux"))))]
    None
}

/// One disposable comparison pane, served by Mellow's Ladybird helper.
/// It has no saved profile, so permissions, files, capture, downloads,
/// the inspector and the blocker stay unavailable. Linux is for tests.
#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
pub fn browse_ladybird(binary: &std::path::Path, url: &str, size: Size) -> Result<Box<dyn Host>> {
    anyhow::ensure!(
        binary.is_absolute(),
        "The Ladybird helper path must be absolute."
    );
    Ok(Box::new(PipeHost::launch(
        binary.to_owned(),
        url.to_owned(),
        size,
        Backend::LadybirdBrowser,
    )?))
}

pub fn browse(binary: PathBuf, url: String, size: Size, shield: bool) -> Result<Box<dyn Host>> {
    Ok(Box::new(PipeHost::launch(
        binary,
        url,
        size,
        Backend::Chromium {
            filtering: shield,
            inspector: false,
            linked: false,
        },
    )?))
}
/// Allow Chromium to open its own DevTools, docked below the page. Preview,
/// protected sessions and the lab use the default host without this capability.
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
            inspector: pipe::chromium_tools(),
            linked: false,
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

/// WebKitGTK is optional on Linux. An executable on disk is insufficient:
/// dynamic dependencies and the surface protocol must both be usable.
pub fn webkit_helper() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        static PROBED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        PROBED
            .get_or_init(|| {
                let path = optional::requested_webkit()?;
                probe_webkit(&path).then_some(path)
            })
            .clone()
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(target_os = "linux")]
fn probe_webkit(path: &std::path::Path) -> bool {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    let Ok(mut child) = Command::new(path)
        .env_clear()
        .current_dir("/")
        .arg("--probe")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
    else {
        return false;
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return false;
                }
                let expected = format!("{}\n", mellow_surface::webkit_protocol());
                use rustix::fs::{OFlags, fcntl_setfl};
                use std::io::Read;
                let Some(mut pipe) = child.stdout.take() else {
                    return false;
                };
                // A stale binary could leave another process holding the
                // pipe open. The probe must never wait for that process.
                if fcntl_setfl(&pipe, OFlags::NONBLOCK).is_err() {
                    return false;
                }
                let mut reply = [0; 128];
                return pipe
                    .read(&mut reply)
                    .is_ok_and(|n| reply[..n] == *expected.as_bytes());
            }
            Ok(None) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn webkit_requires_the_exact_helper_protocol() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("mellow-webkit");
    assert!(!probe_webkit(&path));
    let install = |reply: &str| {
        std::fs::write(
            &path,
            format!("#!/bin/sh\n[ \"$1\" = --probe ] || exit 1\necho '{reply}'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    install(&format!("{}-webkit", mellow_surface::WEB_PROTOCOL));
    assert!(!probe_webkit(&path));
    install(&format!("{}-webkit-v5", mellow_surface::WEB_PROTOCOL));
    assert!(!probe_webkit(&path));
    install(&mellow_surface::webkit_protocol());
    assert!(probe_webkit(&path));
}

/// The only Chromium this installation runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chromium {
    pub path: PathBuf,
}

impl Chromium {
    pub fn configured(&self) -> bool {
        self.path.is_file()
    }

    fn resolve(dir: &std::path::Path, explicit: Option<PathBuf>, packaged: bool) -> Option<Self> {
        let path = if cfg!(target_os = "macos") {
            dir.parent()?
                .join("Helpers/mellowcef.app/Contents/MacOS/mellowcef")
        } else {
            dir.join("cef")
                .join(format!("mellowcef{}", std::env::consts::EXE_SUFFIX))
        };
        // A release never searches outside its own package, even when damaged.
        if packaged || path.is_file() {
            return Some(Self { path });
        }
        let path = explicit
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| Some(dir.parent()?.join("cef/debug/mellowcef")))?;
        path.is_file().then_some(Self { path })
    }
}

pub fn chromium() -> Option<Chromium> {
    Chromium::resolve(
        std::env::current_exe().ok()?.parent()?,
        std::env::var_os("MELLOW_CEF_OSR").map(PathBuf::from),
        !cfg!(debug_assertions),
    )
}

/// After explicit confirmation, open only this page in a fresh Chromium
/// process. Regardless of the source engine, this view never joins a Space,
/// accepts another navigation, or gets file, permission or inspection access.
pub fn browse_unfiltered_once(url: String, size: Size) -> Result<Box<dyn Host>> {
    let binary = chromium().ok_or_else(|| anyhow::anyhow!("The Chromium helper is missing."))?;
    Ok(Box::new(PipeHost::launch(
        binary.path,
        url,
        size,
        Backend::Unfiltered,
    )?))
}

/// Disposable comparisons always have their own in-memory profile.
pub fn compare_chromium(url: String, size: Size, _private: bool) -> Result<Box<dyn Host>> {
    let chromium = chromium().ok_or_else(|| anyhow::anyhow!("The Chromium helper is missing."))?;
    Ok(Box::new(PipeHost::launch(
        chromium.path,
        url,
        size,
        Backend::Chromium {
            filtering: true,
            inspector: false,
            linked: true,
        },
    )?))
}

#[test]
fn packages_ignore_leftover_or_inherited_chromium() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("app");
    let old = dir
        .join("cef-ubo")
        .join(format!("mellowcef{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(old.parent().unwrap())?;
    std::fs::write(&old, "")?;
    let find = || Chromium::resolve(&dir, Some(old.clone()), true).unwrap();
    let expected = if cfg!(target_os = "macos") {
        home.path()
            .join("Helpers/mellowcef.app/Contents/MacOS/mellowcef")
    } else {
        dir.join("cef").join(old.file_name().unwrap())
    };
    assert_eq!(find().path, expected);
    assert!(!find().configured());
    std::fs::create_dir_all(expected.parent().unwrap())?;
    std::fs::write(&expected, "")?;
    assert_eq!(find().path, expected);
    assert!(find().configured());
    Ok(())
}

/// Static limits of the desktop adapters. Chromium sees HTTP requests in CEF,
/// but the WebSocket handshake bypasses its resource request handler.
pub fn capabilities(engine: Engine) -> mellow_surface::Capabilities {
    use Engine::*;
    use mellow_surface::{Capabilities, SiteScope};
    Capabilities {
        network: true,
        websockets: matches!(engine, Gecko) || (engine == WebKit && cfg!(target_os = "linux")),
        redirects: engine != WebKit,
        removeparam: engine != WebKit,
        cosmetic: true,
        procedural: engine != Ladybird,
        scriptlets: engine != Ladybird,
        csp: matches!(engine, Gecko | Ladybird),
        stop: true,
        counts: matches!(engine, Chromium | Gecko),
        site_scope: if engine == Ladybird {
            SiteScope::ExactHost
        } else {
            SiteScope::Domain
        },
    }
}

#[test]
fn stock_chromium_cannot_filter_websockets_or_attach_csp() {
    let limits = capabilities(Engine::Chromium);
    assert!(limits.network && limits.stop && limits.counts);
    assert!(!limits.websockets && !limits.csp);
}
