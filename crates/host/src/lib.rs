//! Local, per-generation host handles used by the desktop lab.
#[cfg(any(windows, target_os = "linux"))]
pub mod acceleration;
mod comparison;
#[cfg(feature = "ladybird-guide")]
pub mod guide;
#[cfg(target_os = "linux")]
pub mod optional;
mod pipe;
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
pub use mellow_surface::{ColorScheme, compare};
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
    /// Tell the owning window when frames or events arrive. Callers must
    /// drain pending output after subscribing and keep a fallback timer.
    fn wake_on_output(&self, _wake: &std::task::Waker) -> bool {
        false
    }
    /// A snapshot for diagnostics only. A dispatch can race the caller.
    fn opening_status(&self) -> Option<OpeningStatus> {
        None
    }
    fn web(&self, _action: WebAction) {}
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
    /// This Chromium page runs full uBlock Origin, with its own controls.
    fn has_ublock(&self) -> bool {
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
            filter: LadybirdFilter::Ublock,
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
            ublock: false,
            inspector: false,
            linked: false,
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

/// The only Chromium this installation runs. Packages can ship a patched
/// runtime with uBlock Origin. A source tree or a Mac app without one uses
/// stock CEF with the built-in blocker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chromium {
    pub path: PathBuf,
    pub ublock: bool,
}

impl Chromium {
    /// A configured uBlock Origin runtime counts even when its files are
    /// gone. Its pages then fail with an error. They never open in another
    /// Chromium, which would have other sign-ins and no uBlock Origin.
    pub fn configured(&self) -> bool {
        self.ublock || self.path.is_file()
    }

    fn resolve(
        explicit: Option<PathBuf>,
        stock: Option<PathBuf>,
        dir: Option<&std::path::Path>,
        bundled: bool,
    ) -> Option<Self> {
        if let Some(path) = explicit {
            return Some(Self { path, ublock: true });
        }
        // Stock Chromium is for a source build. A package has its own runtime.
        if let Some(path) = stock.filter(|_| !bundled) {
            return Some(Self {
                path,
                ublock: false,
            });
        }
        let dir = dir?;
        if cfg!(target_os = "macos") {
            return Self::in_app(dir, bundled);
        }
        let (patched, stock) = {
            use std::env::consts::EXE_SUFFIX;
            let helper = |name| dir.join(name).join(format!("mellowcef{EXE_SUFFIX}"));
            (
                (bundled || dir.join("cef-ubo").symlink_metadata().is_ok())
                    .then(|| helper("cef-ubo")),
                helper("cef"),
            )
        };
        if let Some(path) = patched {
            return Some(Self { path, ublock: true });
        }
        #[cfg(all(target_os = "linux", debug_assertions))]
        let stock = if stock.is_file() {
            stock
        } else {
            dir.parent()?.join("cef/debug/mellowcef")
        };
        stock.is_file().then_some(Self {
            path: stock,
            ublock: false,
        })
    }

    /// A Mac app has one nested Chromium app. The patched one carries the
    /// extension in its resources. `dir` is the outer `Contents/MacOS`. If
    /// either half is gone, the helper refuses to open pages.
    fn in_app(dir: &std::path::Path, bundled: bool) -> Option<Self> {
        let path = dir
            .parent()?
            .join("Helpers/mellowcef.app/Contents/MacOS/mellowcef");
        let extension = path.parent()?.with_file_name("Resources/mellow-ublock");
        let ublock = bundled || extension.symlink_metadata().is_ok();
        (ublock || path.is_file()).then_some(Self { path, ublock })
    }
}

/// The packager looks for this text. It only ships the patched runtime with
/// a desktop that insists on it, and the other way around.
fn bundled_ublock() -> bool {
    const MARKER: Option<&str> = if cfg!(feature = "bundled-ubo") {
        Some("mellow-chromium/bundled-ubo/1")
    } else {
        None
    };
    std::hint::black_box(MARKER).is_some()
}

/// Developers and tests can point to a helper outside the package. An empty
/// variable is the same as an unset one.
pub fn chromium() -> Option<Chromium> {
    use std::env;
    let var = |name| {
        env::var_os(name)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    };
    let exe = env::current_exe().ok();
    Chromium::resolve(
        var("MELLOW_CEF_UBO"),
        var("MELLOW_CEF_OSR"),
        exe.as_deref().and_then(|path| path.parent()),
        bundled_ublock(),
    )
}

/// One disposable comparison pane. A private comparison comes from a
/// protected Space and keeps its site data in memory, like Preview.
pub fn compare_chromium(url: String, size: Size, private: bool) -> Result<Box<dyn Host>> {
    let chromium = chromium().ok_or_else(|| anyhow::anyhow!("The Chromium helper is missing."))?;
    if private || !chromium.ublock {
        return Ok(Box::new(PipeHost::launch(
            chromium.path,
            url,
            size,
            Backend::Chromium {
                filtering: true,
                ublock: false,
                inspector: false,
                linked: true,
            },
        )?));
    }
    anyhow::ensure!(
        chromium.path.is_absolute(),
        "The Chromium helper path must be absolute."
    );
    Ok(Box::new(PipeHost::launch(
        chromium.path,
        url,
        size,
        Backend::Chromium {
            ublock: true,
            filtering: false,
            inspector: false,
            linked: true,
        },
    )?))
}

#[cfg(test)]
#[test]
fn a_mac_app_runs_only_the_chromium_inside_it() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("Mellow Next.app/Contents/MacOS");
    let nested = dir.with_file_name("Helpers/mellowcef.app/Contents");
    let path = nested.join("MacOS/mellowcef");
    let extension = nested.join("Resources/mellow-ublock");
    let find = |bundled| Chromium::in_app(&dir, bundled).map(|c| (c.path, c.ublock));
    std::fs::create_dir_all(&dir)?;
    assert_eq!(find(false), None);
    // A build that ships uBlock Origin reports its missing files.
    assert_eq!(find(true), Some((path.clone(), true)));
    std::fs::create_dir_all(nested.join("MacOS"))?;
    std::fs::write(&path, "")?;
    assert_eq!(find(false), Some((path.clone(), false)));
    std::fs::create_dir_all(&extension)?;
    assert_eq!(find(false), Some((path.clone(), true)));
    std::fs::remove_file(&path)?;
    assert_eq!(find(false), Some((path, true)));
    Ok(())
}

#[cfg(all(test, not(target_os = "macos")))]
#[test]
fn a_broken_ublock_runtime_never_falls_back_to_stock_chromium() -> Result<()> {
    use std::env::consts::EXE_SUFFIX;
    let home = tempfile::tempdir()?;
    let dir = home.path().join("app");
    let name = format!("mellowcef{EXE_SUFFIX}");
    let find = |bundled| Chromium::resolve(None, None, Some(&dir), bundled);
    std::fs::create_dir_all(dir.join("cef"))?;
    assert_eq!(find(false), None);
    let patched = Chromium {
        path: dir.join("cef-ubo").join(&name),
        ublock: true,
    };
    // A packaged build, without any of its Chromium files.
    assert_eq!(find(true), Some(patched.clone()));
    assert!(patched.configured());
    // An older package left its stock helper in the same folder.
    let stock = dir.join("cef").join(&name);
    std::fs::write(&stock, "")?;
    assert_eq!(find(true), Some(patched.clone()));
    let source = find(false).unwrap();
    assert_eq!((source.path.as_path(), source.ublock), (&*stock, false));
    std::fs::create_dir(dir.join("cef-ubo"))?;
    assert_eq!(find(false), Some(patched));
    // A terminal or file manager that an earlier version started passes on
    // the stock helper of that version.
    let inherited = PathBuf::from("/earlier/cef/mellowcef");
    let launched = Chromium::resolve(None, Some(inherited), Some(&dir), true);
    assert_eq!(launched, find(true));
    let elsewhere = PathBuf::from("/elsewhere");
    let explicit = Chromium::resolve(Some(elsewhere.clone()), Some(stock), Some(&dir), true);
    assert_eq!(
        explicit,
        Some(Chromium {
            path: elsewhere,
            ublock: true
        })
    );
    Ok(())
}
