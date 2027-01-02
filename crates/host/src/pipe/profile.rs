//! Local engine storage. One owner per browser partition.
//! The parent routes typed commands and rendered pages. Site data stays
//! inside the engine and never travels on the surface protocol.
use super::*;
use mellow_sites::{Engine, Store};
use mellow_surface::{ProfileCommand, ProfileReply, ViewId};
use std::collections::BTreeMap;
use std::num::NonZeroU32 as SpaceKey;

const LIMIT: usize = 32;
const SAVE_GRACE: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct SiteData {
    keyed: bool,
    last_key: u32,
    selected: Option<mellow_model::Id>,
    spaces: BTreeMap<mellow_model::Id, (SpaceKey, rules::Settings)>,
    settings: rules::Settings,
    restricted: bool,
    /// The next view is a pane of a linked comparison.
    linking: bool,
    saved: Option<Store>,
    chromium: Option<Pool>,
    gecko: Option<Pool>,
    webkit: Option<Pool>,
    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    ladybird_browser: Option<Pool>,
    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    ladybird: Option<Pool>,
    draining: Vec<Pool>,
}

impl SiteData {
    /// Shared storage requires a named policy for every view, including panes
    /// and popups. Only the opaque key reaches a helper.
    pub fn keyed(saved: Option<Store>) -> Self {
        Self {
            keyed: true,
            saved,
            ..Self::default()
        }
    }

    /// Register the Space before opening its first view. Updates reach all its
    /// engines, including processes that are starting or draining. Each view
    /// acknowledges on its own route and changes policy on its next navigation.
    pub fn set_rules_for(
        &mut self,
        space: mellow_model::Id,
        overlay: mellow_surface::Overlay,
        filtering: Option<bool>,
    ) -> Result<u64> {
        ensure!(self.keyed, rules::UNAVAILABLE);
        if let Some((_, current)) = self.spaces.get(&space)
            && current.overlay == overlay
            && current.filtering == filtering
        {
            return Ok(current.generation);
        }
        let settings = rules::Settings {
            overlay,
            filtering,
            ..Default::default()
        };
        settings.validate()?;
        let key = if let Some((key, _)) = self.spaces.get(&space) {
            *key
        } else {
            ensure!(
                self.spaces.len() < mellow_surface::MAX_SPACE_KEYS,
                rules::UNAVAILABLE
            );
            self.last_key = self.last_key.checked_add(1).context(rules::UNAVAILABLE)?;
            SpaceKey::new(self.last_key).unwrap()
        };
        let generation = settings.generation;
        for pool in self.pools() {
            if pool.hub.delivery.update_space(key, &settings, false) {
                let _ = pool.wake.try_send(());
            }
        }
        self.spaces.insert(space, (key, settings));
        Ok(generation)
    }

    /// Scope only this synchronous open. The returned host retains its key
    /// independently of focus, even if a different Space opens the next view.
    pub fn in_space<T>(
        &mut self,
        space: mellow_model::Id,
        open: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            self.keyed && self.spaces.contains_key(&space),
            rules::UNAVAILABLE
        );
        let previous = self.selected.replace(space);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open(self)));
        self.selected = previous;
        match result {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    pub fn open_chromium_in(
        &mut self,
        space: mellow_model::Id,
        chromium: &crate::Chromium,
        url: String,
        size: Size,
    ) -> Result<Box<dyn Host>> {
        self.in_space(space, |profile| profile.open_chromium(chromium, url, size))
    }

    pub fn gecko_in(
        &mut self,
        space: mellow_model::Id,
        binary: PathBuf,
        url: String,
        size: Size,
    ) -> Result<Box<dyn Host>> {
        self.in_space(space, |profile| profile.gecko(binary, url, size))
    }

    pub fn compare_in(
        &mut self,
        space: mellow_model::Id,
        engine: &str,
        url: String,
        size: Size,
    ) -> Result<Box<dyn Host>> {
        self.in_space(space, |profile| profile.compare(engine, url, size))
    }

    #[cfg(target_os = "linux")]
    pub fn webkit_in(
        &mut self,
        space: mellow_model::Id,
        binary: PathBuf,
        url: String,
        size: Size,
        shield: bool,
    ) -> Result<Box<dyn Host>> {
        self.in_space(space, |profile| profile.webkit(binary, url, size, shield))
    }

    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    pub fn ladybird_in(
        &mut self,
        space: mellow_model::Id,
        binary: PathBuf,
        url: String,
        size: Size,
    ) -> Result<Box<dyn Host>> {
        self.in_space(space, |profile| profile.ladybird(binary, url, size))
    }

    /// Retire the key on Space deletion or close. A later registration of the
    /// same Space receives a fresh number. Never recycle a number for this pool.
    pub fn drop_space(&mut self, space: mellow_model::Id) {
        let Some((key, _)) = self.spaces.remove(&space) else {
            return;
        };
        for pool in self.pools() {
            let mut routes = pool.hub.routes.lock().unwrap();
            routes.retain(|_, route| {
                if route.space != Some(key) {
                    return true;
                }
                route.state.discard();
                route.control.cancel();
                *route.state.error.lock().unwrap() = Some(rules::UNAVAILABLE.into());
                route.state.notify_window();
                false
            });
            pool.hub.delivery.drop_space(key);
            let _ = pool.wake.try_send(());
        }
    }

    /// Fixture hook. Call before opening the first view. The receiver signals
    /// that the helper connected. Send () to release the first rules write.
    #[doc(hidden)]
    pub fn defer_first_rules(&mut self) -> (Receiver<()>, SyncSender<()>) {
        let (notify, started) = mpsc::sync_channel(1);
        let (release, wait) = mpsc::sync_channel(1);
        self.settings.defer = Some(Arc::new(Mutex::new(Some((notify, wait)))));
        (started, release)
    }

    /// Apply the session's merged Space overlay to every engine in this Space,
    /// including starting profiles and linked panes. No custom text is written
    /// to disk. The default enables filtering with the installed lists.
    ///
    /// Each open view acknowledges the generation with RulesApplied. Initial
    /// opens do too. Unchanged settings reuse the generation without sending.
    pub fn set_rules(
        &mut self,
        overlay: mellow_surface::Overlay,
        filtering: Option<bool>,
    ) -> Result<u64> {
        ensure!(!self.keyed, rules::UNAVAILABLE);
        if self.settings.overlay == overlay && self.settings.filtering == filtering {
            return Ok(self.settings.generation);
        }
        let next = rules::Settings {
            overlay,
            filtering,
            ..self.settings.clone()
        };
        next.validate()?;
        self.settings = next;
        Ok(self.publish())
    }
    fn publish(&mut self) -> u64 {
        self.settings.generation = rules::generation();
        for pool in self.pools() {
            pool.hub.delivery.set(self.settings.clone());
            let _ = pool.wake.try_send(());
        }
        self.settings.generation
    }
    /// Use a caller-owned immutable rules file for an engine fixture. Keep
    /// the directory and library unchanged for the lifetime of the profile.
    #[doc(hidden)]
    pub fn set_compiled_rules(
        &mut self,
        ready: mellow_filters::Ready,
        library: PathBuf,
    ) -> Result<u64> {
        if let Some((old, path)) = &self.settings.explicit {
            ensure!(
                old.path.parent() == ready.path.parent() && path == &library,
                rules::UNAVAILABLE
            );
        }
        self.settings.explicit = Some((ready, library));
        Ok(self.publish())
    }
    /// As above, for WebKit. Each name is the SHA-256 of a JSON list in the
    /// same folder, in attach order.
    #[doc(hidden)]
    pub fn set_compiled_webkit_rules(
        &mut self,
        ready: mellow_filters::Ready,
        lists: Vec<String>,
        library: PathBuf,
    ) -> Result<u64> {
        self.settings.explicit_lists = lists;
        self.set_compiled_rules(ready, library)
    }
    /// At least one view in this engine has acknowledged this generation.
    pub fn rules_applied(&self, engine: crate::Engine, generation: u64) -> bool {
        self.pools().any(|p| {
            p.hub.delivery.status.applied.load(Ordering::Acquire) >= generation
                && matches!(
                    (p.engine, engine),
                    (Engine::Chromium, crate::Engine::Chromium)
                        | (Engine::Gecko, crate::Engine::Gecko)
                        | (Engine::WebKit, crate::Engine::WebKit)
                        | (Engine::Ladybird, crate::Engine::Ladybird)
                )
        })
    }
    /// A protected partition still owns a shared engine profile. Keep the
    /// developer tools and media-capture capability off even for the first tab.
    pub fn restricted(saved: Option<Store>) -> Self {
        Self {
            restricted: true,
            saved,
            ..Self::default()
        }
    }

    pub fn is_restricted(&self) -> bool {
        self.restricted
    }

    /// The profile that a linked comparison may share. A protected Space
    /// never lends its own, so its panes start empty and leave nothing.
    pub fn for_comparison(&mut self, protected: bool) -> Option<&mut Self> {
        (!protected && !self.restricted).then_some(self)
    }

    /// Open a pane of a linked comparison in this same profile. It shares
    /// the sign-ins and site data of the tabs here. The pane can answer
    /// questions about its controls. Other tabs in the process never can.
    /// It gets no files, camera, microphone or developer tools.
    pub(crate) fn linked(
        &mut self,
        open: impl FnOnce(&mut Self) -> Result<Box<dyn Host>>,
    ) -> Result<Box<dyn Host>> {
        self.linking = true;
        let host = open(self);
        self.linking = false;
        host
    }

    pub fn saved(store: Store) -> Self {
        Self {
            saved: Some(store),
            ..Self::default()
        }
    }

    pub fn generation(&self) -> Option<mellow_model::Id> {
        self.saved.as_ref().map(Store::id)
    }

    fn pools(&self) -> impl Iterator<Item = &Pool> {
        let active = self.chromium.iter().chain(&self.gecko).chain(&self.webkit);
        #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
        let active = active.chain(&self.ladybird_browser);
        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
        let active = active.chain(&self.ladybird);
        active.chain(&self.draining)
    }

    pub fn releasing_capture(&self) -> bool {
        self.pools().any(|pool| pool.hub.capture.releasing())
    }

    pub fn in_use(&self) -> bool {
        self.saved.is_some() || self.pools().next().is_some()
    }

    /// Signal all supervisors before joining any of them. The caller drops
    /// the returned profiles in the background after hiding the Space.
    #[must_use]
    pub fn retire(&mut self) -> Self {
        let retired = std::mem::take(self);
        self.keyed = retired.keyed;
        for pool in retired.pools() {
            pool.stop();
        }
        retired
    }

    pub fn chromium(
        &mut self,
        binary: PathBuf,
        url: String,
        size: Size,
        shield: bool,
    ) -> Result<Box<dyn Host>> {
        self.open(
            binary,
            url,
            size,
            Backend::Chromium {
                filtering: shield,
                inspector: !self.restricted && desktop_available(),
                linked: false,
            },
        )
    }

    /// Open a page in this installation's only Chromium runtime.
    pub fn open_chromium(
        &mut self,
        chromium: &crate::Chromium,
        url: String,
        size: Size,
    ) -> Result<Box<dyn Host>> {
        self.chromium(chromium.path.clone(), url, size, true)
    }
    pub fn gecko(&mut self, binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
        self.open(
            binary,
            url,
            size,
            Backend::Gecko {
                inspector: !self.restricted,
            },
        )
    }

    #[cfg(target_os = "linux")]
    pub fn webkit(
        &mut self,
        binary: PathBuf,
        url: String,
        size: Size,
        shield: bool,
    ) -> Result<Box<dyn Host>> {
        ensure!(
            binary.is_absolute(),
            "The WebKit helper path must be absolute."
        );
        self.open(
            binary,
            url,
            size,
            Backend::WebKit {
                filtering: shield,
                dedicated: false,
            },
        )
    }

    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    pub fn ladybird(&mut self, binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
        ensure!(
            !self.restricted,
            "Ladybird is unavailable in protected Spaces."
        );
        ensure!(
            binary.is_absolute(),
            "The Ladybird helper path must be absolute."
        );
        self.open(binary, url, size, Backend::LadybirdBrowser)
    }

    /// Only the offline storage fixture can use this lab profile. No
    /// command or saved preference in the browser can select this path.
    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    pub fn ladybird_probe(
        &mut self,
        binary: PathBuf,
        url: String,
        size: Size,
    ) -> Result<Box<dyn Host>> {
        ensure!(
            binary.is_absolute(),
            "Ladybird requires an absolute helper path."
        );
        let filter = ladybird_filter(&url)?;
        ensure!(
            !url.ends_with("/uploads") || (!self.restricted && self.saved.is_none()),
            "The Ladybird file selection test needs a temporary profile outside any isolated Space."
        );
        ensure!(
            filter.is_none() || (self.saved.is_some() && self.ladybird.is_none()),
            "Ladybird profile tests need a separate lab store."
        );
        let textures = !self.restricted
            && self.saved.is_none()
            && filter.is_none()
            && std::env::var("MELLOW_LADYBIRD_TEXTURES").as_deref() == Ok("1");
        self.open(
            binary,
            url,
            size,
            Backend::LadybirdProfile { filter, textures },
        )
    }

    fn open(
        &mut self,
        binary: PathBuf,
        url: String,
        size: Size,
        backend: Backend,
    ) -> Result<Box<dyn Host>> {
        ensure!(web_url(&url), "This web address cannot open here.");
        let named = if self.keyed {
            let id = self.selected.context(rules::UNAVAILABLE)?;
            Some(self.spaces.get(&id).context(rules::UNAVAILABLE)?)
        } else {
            None
        };
        let linked = self.linking;
        self.draining.retain(Pool::running);
        let (slot, engine, shield) = match backend {
            Backend::Chromium { filtering, .. } => {
                (&mut self.chromium, Engine::Chromium, filtering)
            }
            Backend::Gecko { .. } => (&mut self.gecko, Engine::Gecko, true),
            #[cfg(target_os = "linux")]
            Backend::WebKit { filtering, .. } => (&mut self.webkit, Engine::WebKit, filtering),
            #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
            Backend::LadybirdProfile { .. } => (&mut self.ladybird, Engine::LadybirdLab, true),
            #[cfg(target_os = "linux")]
            Backend::LadybirdProbe { .. } => bail!("Probe pages require separate storage."),
            #[cfg(feature = "ladybird-guide")]
            Backend::LadybirdGuide => bail!("Probe pages require separate storage."),
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            Backend::LadybirdBrowser => (&mut self.ladybird_browser, Engine::Ladybird, false),
            Backend::Unfiltered | Backend::Probe { .. } => {
                bail!("Probe pages require separate storage.")
            }
        };
        debug_assert!(slot.as_ref().is_none_or(|pool| pool.engine == engine));
        if slot.as_ref().is_some_and(Pool::stopped) {
            self.draining.push(slot.take().unwrap());
        }
        let mut store = self.saved.clone();
        if store.is_some() && slot.as_ref().is_none_or(|pool| !pool.hub.saved) {
            // A confirmed restart may have needed a temporary profile.
            // New tabs should go back to the saved one as soon as possible.
            let mut resumed = None;
            for (index, old) in self.draining.iter().enumerate() {
                if old.engine != engine {
                    continue;
                }
                match old.hub.resume_saved() {
                    SavedProfile::Gone => continue,
                    SavedProfile::Busy => store = None,
                    SavedProfile::Ready => resumed = Some(index),
                }
                break;
            }
            if store.is_some() {
                let ready = resumed.map(|index| self.draining.swap_remove(index));
                if let Some(temporary) = std::mem::replace(slot, ready) {
                    // A temporary tab may now contain a draft of its own.
                    temporary.hub.retired.store(true, Ordering::Release);
                    self.draining.push(temporary);
                }
            }
        }
        if slot.is_none() {
            *slot = Some(Pool::start(
                binary,
                backend,
                engine,
                store,
                self.restricted,
                self.settings.clone(),
            )?);
        }
        let pool = slot.as_mut().unwrap();
        Ok(Box::new(pool.open(url, size, shield, linked, named)?))
    }
}

struct Opening {
    size: Size,
    shield: bool,
    linked: bool,
    url: String,
    phase: Phase,
}

#[derive(Clone, Copy)]
enum Phase {
    Queued,
    Waiting,
    Ready,
}

struct Route {
    space: Option<SpaceKey>,
    linked: bool,
    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    file_fixture: Option<String>,
    open: Option<Opening>,
    state: Arc<State>,
    control: Arc<Pending>,
}

enum SavedProfile {
    Gone,
    Busy,
    Ready,
}

#[derive(Default)]
pub(super) struct Hub {
    delivery: rules::Delivery,
    pub(super) renderer: std::sync::OnceLock<renderer::Check>,
    pub(super) capture: capture::Watch,
    can_capture: bool,
    can_transfer_files: bool,
    pub(super) saved: bool,
    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    test_files: bool,
    pub(super) staging: std::sync::OnceLock<PathBuf>,
    native: bool,
    #[cfg(target_os = "linux")]
    seat: Option<Mutex<seat::Seat>>,
    #[cfg(target_os = "linux")]
    graphics: Mutex<Option<std::os::unix::net::UnixStream>>,
    #[cfg(target_os = "windows")]
    graphics: std::sync::OnceLock<Mutex<mellow_surface::direct3d::Imports>>,
    #[cfg(target_os = "linux")]
    supervisor: std::sync::OnceLock<thread::Thread>,
    stop: AtomicBool,
    retired: AtomicBool,
    /// A page was committed. Until then a start can still fail.
    opened: AtomicBool,
    last_heartbeat: Mutex<Option<Instant>>,
    scheme: crate::scheme::Follower,
    routes: Mutex<BTreeMap<ViewId, Route>>,
}

#[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
fn ladybird_filter(url: &str) -> Result<Option<&'static str>> {
    let tls = url.starts_with("https://");
    let (port, path) = url
        .strip_prefix(if tls {
            "https://127.0.0.1:"
        } else {
            "http://127.0.0.1:"
        })
        .and_then(|u| u.split_once('/'))
        .context("Ladybird requires a local test page.")?;
    ensure!(
        port.parse::<std::num::NonZeroU16>()
            .is_ok_and(|n| n.to_string() == port),
        "Ladybird requires a local test page."
    );
    if tls {
        ensure!(
            matches!(path, "field-check" | "field-check?save"),
            "Ladybird requires a local test page."
        );
        return Ok(None);
    }
    match path {
        #[cfg(feature = "audio-tests")]
        "tone-a" | "tone-b" if super::audio::private_lab() => Ok(None),
        "editor" | "corner" | "write-state" | "read-state" | "write-saved" | "crash-view"
        | "permissions" | "observe" | "screen" | "ime" | "busy" | "cinema" | "movie"
        | "lookout" | "preedit" | "animation" | "uploads" | "files" | "reader" => Ok(None),
        "write-filter" => Ok(Some("install")),
        "read-filter" | "picker" | "dynamic" => Ok(Some("read")),
        _ => bail!("Ladybird requires a local test page."),
    }
}

impl Route {
    fn refuse_files(&self, event: &WebEvent) -> Option<Control> {
        use mellow_surface::{DownloadCommand, DownloadEvent, UploadEvent, UploadReply};
        match event {
            WebEvent::Download(DownloadEvent::Offer(offer)) => {
                #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                if let Some(origin) = self
                    .file_fixture
                    .as_deref()
                    .and_then(|url| url.strip_suffix("/files"))
                    && matches!(
                        offer.url.strip_prefix(origin),
                        Some("/file-ticket" | "/long-transfer" | "/download")
                    )
                    && offer.bytes.is_some_and(|size| size <= 16 * 1024 * 1024)
                {
                    return None;
                }
                Some(Control::Download(DownloadCommand::Cancel(offer.id)))
            }
            WebEvent::Upload(UploadEvent::Show(request)) => {
                // Bind file selection to its own offline view. Other tests
                // can run on the same origin and in the same helper.
                #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                if self
                    .file_fixture
                    .as_ref()
                    .is_some_and(|url| url.ends_with("/uploads") && request.matches(url))
                {
                    return None;
                }
                Some(Control::Upload(UploadReply::cancel(request.id)))
            }
            WebEvent::Capture(crate::CaptureEvent::Asked(request)) if self.linked => {
                Some(Control::Capture(crate::CaptureCommand::Cancel(request.id)))
            }
            _ => None,
        }
    }
}

impl Hub {
    #[cfg(target_os = "windows")]
    fn chromium(&self, process: &mut Command) -> Result<Connection> {
        if !crate::acceleration::shared() || process.get_args().any(|arg| arg == "--disable-gpu") {
            return Connection::piped(process);
        }
        if !texture_probe::available() {
            return Connection::piped(process.arg("--disable-gpu"));
        }
        let connection = Connection::piped(process.env("MELLOW_D3D11", "1"))?;
        let source = mellow_surface::direct3d::Imports::new(&connection.child.child)?;
        if let Err(new) = self.graphics.set(Mutex::new(source)) {
            *self.graphics.get().unwrap().lock().unwrap() = new.into_inner().unwrap();
        }
        Ok(connection)
    }

    #[cfg(target_os = "linux")]
    fn chromium(&self, process: &mut Command) -> Result<Connection> {
        if !crate::acceleration::chromium_shared()
            || !process
                .get_args()
                .any(|arg| arg == "--ozone-platform=wayland")
            || process.get_args().any(|arg| arg == "--disable-gpu")
        {
            return Connection::piped(process);
        }
        self.graphics_connection(process)
    }

    #[cfg(target_os = "linux")]
    fn graphics_connection(&self, process: &mut Command) -> Result<Connection> {
        use std::{os::fd::OwnedFd, os::unix::net::UnixStream};
        // Reuse the reverse direction of the private command socket. A
        // small kernel queue bounds the number of GPU allocations in flight.
        // No filesystem address, inherited side channel or listener is needed.
        let (controller, helper) = UnixStream::pair()?;
        rustix::net::sockopt::set_socket_send_buffer_size(&helper, 2048)?;
        process
            .stdin(Stdio::from(OwnedFd::from(helper)))
            .env("MELLOW_DMABUF", "2");
        *self.graphics.lock().unwrap() = Some(controller.try_clone()?);
        let mut child = Process::spawn(process)?;
        let output = child
            .child
            .stdout
            .take()
            .context("Missing graphics output pipe.")?;
        Ok(Connection {
            child,
            output: Box::new(output),
            input: Box::new(controller),
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn notify(&self) {
        if let Some(thread) = self.supervisor.get() {
            thread.unpark();
        }
    }

    #[cfg(target_os = "linux")]
    fn paint(&self, display: &mut mellow_wayland::Profile) -> Result<()> {
        let (events, flushed, keyboard) = self
            .seat
            .as_ref()
            .map(|seat| seat.lock().unwrap().take())
            .unwrap_or_default();
        let routes = self.routes.lock().unwrap();
        let mut focus = None;
        let mut layout = BTreeMap::new();
        for (&id, route) in routes.iter() {
            if route.state.stop.load(Ordering::Acquire) {
                continue;
            }
            let Some(output) = &route.state.output else {
                continue;
            };
            let frozen = route.state.frozen.load(Ordering::Acquire);
            if !frozen
                && let Some(focus_time) = &output.focus
                && let Some(since) = *focus_time.lock().unwrap()
            {
                focus = focus.max(Some((since, id)));
            }
            layout.insert(
                id,
                mellow_wayland::Viewport {
                    size: *output.viewport.lock().unwrap(),
                    frozen,
                    focused: !frozen && keyboard == Some(id),
                    resizes: output.resizes.load(Ordering::Acquire),
                },
            );
        }
        if let Some((_, id)) = focus {
            layout.get_mut(&id).unwrap().focused = true;
        }
        // The compositor thread owns GTK buffers and does the expensive
        // composition asynchronously. Exchange only the latest frames.
        let frames = display.dispatch(layout, events, flushed)?;
        for (id, frame) in frames {
            if let Some(route) = routes.get(&id) {
                route.state.publish(Some(frame));
                if let Some(monitor) = &route.control.monitor {
                    monitor.published();
                }
            }
        }
        Ok(())
    }

    pub(super) fn opening_status(&self, id: ViewId) -> Option<crate::OpeningStatus> {
        use crate::OpeningStatus;
        let routes = self.routes.lock().unwrap();
        let route = routes.get(&id)?;
        Some(match route.open.as_ref().map(|opening| opening.phase) {
            Some(Phase::Queued) => OpeningStatus::Queued,
            Some(Phase::Waiting) => OpeningStatus::WaitingForHelper,
            Some(Phase::Ready) => OpeningStatus::Prepared,
            None => OpeningStatus::Dispatched,
        })
    }

    pub(super) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn responding(&self) -> bool {
        self.last_heartbeat
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
    }

    fn resume_saved(&self) -> SavedProfile {
        if !self.saved || !self.retired.load(Ordering::Acquire) {
            return SavedProfile::Gone;
        }
        let routes = self.routes.lock().unwrap();
        if self.stopping()
            || routes
                .values()
                .all(|route| route.state.stop.load(Ordering::Acquire))
        {
            return SavedProfile::Gone;
        }
        if !self.responding() {
            return SavedProfile::Busy;
        }
        self.retired.store(false, Ordering::Release);
        SavedProfile::Ready
    }

    pub(super) fn restart_stalled(&self, current: ViewId) -> bool {
        if self.retired.load(Ordering::Acquire) {
            return true;
        }
        if self.responding() {
            return false;
        }
        // A confirmed restart can close a saved helper if the caller is its
        // last live tab. Reserve that decision under the same lock as open()
        // so no new tab can join during shutdown. The replacement waits on
        // the original store lease, including while its owner is flushing.
        let routes = self.routes.lock().unwrap();
        if self.saved
            && routes.contains_key(&current)
            && routes
                .iter()
                .all(|(&id, route)| id == current || route.state.stop.load(Ordering::Acquire))
        {
            self.stop.store(true, Ordering::Release);
            return false;
        }
        // Never kill a sibling's draft on a restart. A suspended process
        // can still resume serving its original views until they retire.
        self.retired.store(true, Ordering::Release);
        true
    }

    fn drained(&self) -> bool {
        if !self.retired.load(Ordering::Acquire) {
            return false;
        }
        // resume_saved can reclaim this profile for new tabs under this lock.
        let routes = self.routes.lock().unwrap();
        self.retired.load(Ordering::Acquire)
            && routes
                .values()
                .all(|route| route.state.stop.load(Ordering::Acquire))
    }

    // At most one command for each tab on each pass. Never hold a lock
    // over a pipe or socket write. Opening IDs must be sent in order.
    fn next(&self) -> Vec<ProfileCommand> {
        // Open and DropSpace take these locks in the same order. No new
        // route may appear between draining its RulesFor and sending Open.
        let mut routes = self.routes.lock().unwrap();
        let mut batch = self.delivery.next();
        #[cfg(target_os = "windows")]
        if let Some(graphics) = self.graphics.get()
            && let Some(number) = graphics.lock().unwrap().take_receipt()
        {
            batch.push(ProfileCommand::Received(number));
        }
        if let Some(scheme) = self.scheme.change() {
            batch.push(ProfileCommand::ColorScheme(scheme));
        }
        let mut earlier_pending = false;
        routes.retain(|&id, route| {
            if let Some(first) = &mut route.open {
                if route.state.stop.load(Ordering::Acquire) {
                    return false;
                }
                // A suspended profile could resume after a tab has closed
                // or restarted in another process. Keep the address here
                // until this specific view gets a reply from the UI thread.
                match first.phase {
                    Phase::Queued => {
                        batch.push(ProfileCommand::Prepare(id));
                        first.phase = Phase::Waiting;
                    }
                    Phase::Ready if !earlier_pending => {
                        let first = route.open.take().unwrap();
                        batch.push(ProfileCommand::Open {
                            space: route.space,
                            id,
                            size: first.size,
                            shield: first.shield,
                            // The snapshot already contains the merged switch.
                            filtering: None,
                            linked: first.linked,
                            url: first.url,
                        });
                        return true;
                    }
                    _ => {}
                }
                earlier_pending = true;
                return true;
            }
            if let Some(command) = route.control.pop() {
                let keep = command != Control::Close;
                batch.push(ProfileCommand::Send { id, command });
                keep
            } else {
                true
            }
        });
        batch
    }

    #[cfg(target_os = "linux")]
    fn send_to_gtk(
        &self,
        seat: &Mutex<seat::Seat>,
        message: &ProfileCommand,
        writer: &mut impl Write,
    ) -> Result<bool> {
        let flushed = seat.lock().unwrap().before_control(message);
        if let Some(flushed) = flushed {
            self.notify();
            flushed
                .recv_timeout(Duration::from_secs(2))
                .context("The display stopped accepting input.")?;
        }
        if self.stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        let edit = seat.lock().unwrap().wait_for_edit(message);
        message.write(writer)?;
        if let Some(edit) = edit {
            return edit
                .recv_timeout(Duration::from_secs(8))
                .context("The page stopped accepting input.");
        }
        Ok(true)
    }

    fn send(&self, receiver: Receiver<()>, output: impl Write) -> Result<()> {
        let mut writer = BufWriter::new(output);
        for () in receiver {
            loop {
                if self.stop.load(Ordering::Acquire) {
                    return ProfileCommand::Shutdown.write(&mut writer);
                }
                // Keep private bodies out of the reusable buffer. Ordinary
                // frames are flushed by ProfileCommand::write before this.
                // Snapshot IDs only. Another pane can block on output,
                // or GTK can still be applying an earlier focus change.
                let forms: Vec<_> = self
                    .routes
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, r)| {
                        r.open.is_none()
                            && !r.state.stop.load(Ordering::Acquire)
                            && r.control.has_form()
                    })
                    .map(|(&id, _)| id)
                    .collect();
                let sent = !forms.is_empty();
                for id in forms {
                    #[cfg(target_os = "linux")]
                    if let Some(seat) = &self.seat {
                        let settle = self
                            .routes
                            .lock()
                            .unwrap()
                            .get(&id)
                            .is_some_and(|route| route.control.needs_settle());
                        if settle
                            && !self.send_to_gtk(
                                seat,
                                &ProfileCommand::SettleInput(id),
                                &mut writer,
                            )?
                            && let Some(route) = self.routes.lock().unwrap().get(&id)
                        {
                            route.state.forms.lock().unwrap().invalidate();
                        }
                    }
                    if self.stop.load(Ordering::Acquire) {
                        return ProfileCommand::Shutdown.write(&mut writer);
                    }
                    let command = self
                        .routes
                        .lock()
                        .unwrap()
                        .get(&id)
                        .and_then(|route| route.control.take_form(&route.state));
                    if let Some(command) = command {
                        mellow_surface::write_forms(writer.get_mut(), Some(id), command)?;
                    }
                }
                let batch = self.next();
                if batch.is_empty() && !sent {
                    break;
                }
                for command in batch {
                    if self.stop.load(Ordering::Acquire) {
                        return ProfileCommand::Shutdown.write(&mut writer);
                    }
                    #[cfg(target_os = "linux")]
                    if let Some(seat) = &self.seat {
                        let check = seat.lock().unwrap().before_native(&command);
                        if let Some(check) = check
                            && (!self.send_to_gtk(seat, &check, &mut writer)?
                                || self.stop.load(Ordering::Acquire))
                        {
                            continue;
                        }
                        let mut command = command;
                        if seat.lock().unwrap().route(&mut command)? {
                            self.notify();
                        } else {
                            self.send_to_gtk(seat, &command, &mut writer)?;
                        }
                        continue;
                    }
                    #[cfg(target_os = "linux")]
                    if self.native
                        && let ProfileCommand::Send {
                            id,
                            command: Control::Input(Input::Resize(_)),
                        } = &command
                    {
                        let ticket = self
                            .routes
                            .lock()
                            .unwrap()
                            .get(id)
                            .and_then(|route| route.control.resize_ticket());
                        if let Some(ticket) = ticket {
                            command.write_gecko_resize(ticket, &mut writer)?;
                            continue;
                        }
                    }
                    command.write(&mut writer)?;
                }
            }
        }
        Ok(())
    }

    fn receive(&self, input: impl Read, wake: SyncSender<()>) -> Result<()> {
        let mut reader = mellow_surface::forms::Reader::new(input);
        while !self.stop.load(Ordering::Acquire) {
            let Some(ProfileReply { id, mut packet }) = ProfileReply::read(&mut reader)? else {
                *self.last_heartbeat.lock().unwrap() = Some(Instant::now());
                continue;
            };
            if let Some(Packet::Event(WebEvent::RulesApplied(g))) = &packet {
                self.delivery.applied(*g);
            }
            if let Some(Packet::Event(WebEvent::RendererProcess(pid))) = packet {
                if let Some(check) = self.renderer.get() {
                    check.received(id, pid);
                }
                continue;
            }
            if matches!(packet, Some(Packet::Prepared)) {
                if let Some(route) = self.routes.lock().unwrap().get_mut(&id)
                    && let Some(open) = &mut route.open
                    && matches!(open.phase, Phase::Waiting)
                {
                    open.phase = Phase::Ready;
                    let _ = wake.try_send(());
                }
                continue;
            }
            #[cfg(target_os = "linux")]
            if let Some(Packet::GeckoPainted(ticket)) = packet {
                ensure!(
                    self.native && self.seat.is_none(),
                    "Unexpected resize receipt."
                );
                if let Some(route) = self.routes.lock().unwrap().get(&id)
                    && let Some(monitor) = &route.control.monitor
                {
                    monitor.painted(ticket, Instant::now());
                }
                continue;
            }
            #[cfg(target_os = "linux")]
            if let Some(Packet::EditHandled(ready)) = packet {
                // A tab may have closed while its final edit was queued.
                self.seat
                    .as_ref()
                    .context("Unexpected edit receipt.")?
                    .lock()
                    .unwrap()
                    .handled(id, ready)?;
                self.notify();
                continue;
            }
            // Drain the matching descriptor before looking up the route.
            // A late frame for a retired tab must not be handed to its sibling.
            #[cfg(target_os = "linux")]
            let texture = if matches!(packet, Some(Packet::Texture)) {
                let socket = self.graphics.lock().unwrap();
                let socket = socket.as_ref().context("Unexpected graphics reply.")?;
                Some(mellow_surface::graphics::DmaBuffer::receive(socket, id)?)
            } else {
                None
            };
            #[cfg(target_os = "windows")]
            let texture = if let Some(Packet::Direct3D(frame)) = &packet {
                let source = self.graphics.get().context("Unexpected graphics reply.")?;
                let image = source.lock().unwrap().receive(*frame)?;
                // Always acknowledge a valid transfer, even after its tab
                // has closed or its renderer is temporarily hidden.
                let _ = wake.try_send(());
                Some(image)
            } else {
                None
            };
            match &packet {
                None => self.capture.closed(id),
                Some(Packet::Event(WebEvent::Capture(event))) => self.capture.observe(id, event),
                _ => {}
            }
            let target = {
                let mut routes = self.routes.lock().unwrap();
                if packet.is_none() {
                    if let Some(route) = routes.remove(&id) {
                        *route.state.error.lock().unwrap() = Some("The page stopped.".into());
                    }
                    continue;
                }
                let Some(route) = routes.get(&id).filter(|r| r.open.is_none()) else {
                    continue;
                };
                // Do not register a request or issue a ticket for any
                // transfer that the Space's policy forbids.
                if (!self.can_transfer_files || route.linked)
                    && let Some(Packet::Event(event)) = &packet
                    && let Some(cancel) = route.refuse_files(event)
                {
                    if route.control.push(cancel) {
                        let _ = wake.try_send(());
                        #[cfg(target_os = "linux")]
                        self.notify();
                    }
                    packet = Some(Packet::Event(WebEvent::Refused));
                }
                route.state.clone()
            };
            // A late frame from a closed or replaced browser has no route
            // to a new page. IDs never repeat during this helper's lifetime.
            if target.stop.load(Ordering::Acquire) {
                continue;
            }
            match packet {
                Some(Packet::Pixels(frame))
                    if !self.native && !target.frozen.load(Ordering::Acquire) =>
                {
                    target.publish(Some(Surface::Pixels(frame)))
                }
                #[cfg(target_os = "linux")]
                Some(Packet::Texture) if !target.frozen.load(Ordering::Acquire) => {
                    target.publish(texture.map(Surface::Texture));
                }
                #[cfg(target_os = "windows")]
                Some(Packet::Direct3D(_)) if !target.frozen.load(Ordering::Acquire) => {
                    target.publish(texture.map(Surface::Texture));
                }
                Some(Packet::Forms(event)) => target.form_event(event),
                Some(Packet::Event(event)) => {
                    if matches!(event, WebEvent::Address { .. }) {
                        self.opened.store(true, Ordering::Release);
                    }
                    #[cfg(target_os = "linux")]
                    if let Some(output) = &target.output
                        && matches!(event, WebEvent::Address { .. })
                    {
                        output.present.store(true, Ordering::Release);
                    }
                    if let WebEvent::Dialog(message) = &event
                        && !target.dialogs.lock().unwrap().record(message)
                    {
                        continue;
                    }
                    if let WebEvent::Upload(message) = &event
                        && !target.upload.lock().unwrap().record(message)
                    {
                        continue;
                    }
                    if let WebEvent::Download(message) = &event
                        && !target.transfer.lock().unwrap().record(message)
                    {
                        continue;
                    }
                    if !target.enqueue(event) {
                        // Only the overflowing view is retired. A page may
                        // never exhaust the queue for other tabs.
                        if !target.stop.swap(true, Ordering::AcqRel) {
                            *target.error.lock().unwrap() =
                                Some("The page generated too many events.".into());
                            if let Some(route) = self.routes.lock().unwrap().get(&id) {
                                self.capture.close(id, Instant::now());
                                route.control.cancel();
                                route.control.push(Control::Close);
                                let _ = wake.try_send(());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    // Invalidate every borrowed host synchronously. A saved engine may
    // still be flushing its database in the background for several seconds.
    fn invalidate_views(&self, reason: &str) {
        let mut routes = self.routes.lock().unwrap();
        let now = Instant::now();
        for &id in routes.keys() {
            self.capture.close(id, now);
        }
        self.stop.store(true, Ordering::Release);
        let retiring = std::mem::take(&mut *routes);
        drop(routes);
        for route in retiring.into_values() {
            route.state.discard();
            route.control.cancel();
            *route.state.error.lock().unwrap() = Some(reason.into());
        }
    }

    fn finish(&self, reason: String) {
        self.invalidate_views(&reason);
        self.capture.clear();
    }
}

/// A single, unsaved window for Preview or a linked comparison. It has
/// neither a store lease nor a shared profile that could open another tab.
#[cfg(target_os = "linux")]
pub fn browse_webkit(binary: PathBuf, url: String, size: Size) -> Result<Box<dyn Host>> {
    ensure!(
        binary.is_absolute(),
        "The WebKit helper path must be absolute."
    );
    ensure!(web_url(&url), "This web address cannot open here.");
    let mut pool = Box::new(Pool::start(
        binary,
        Backend::WebKit {
            filtering: true,
            dedicated: true,
        },
        Engine::WebKit,
        None,
        true,
        rules::Settings::default(),
    )?);
    let mut host = pool.open(url, size, true, false, None)?;
    host.owner = Some(pool);
    host.view = None;
    Ok(Box::new(host))
}

pub(super) struct Pool {
    engine: Engine,
    hub: Arc<Hub>,
    worker: Option<JoinHandle<()>>,
    wake: SyncSender<()>,
    next: u32,
    inspectable: bool,
}
impl Pool {
    fn start(
        binary: PathBuf,
        backend: Backend,
        engine: Engine,
        store: Option<Store>,
        restricted: bool,
        settings: rules::Settings,
    ) -> Result<Self> {
        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
        let test_files = !restricted && store.is_none() && engine == Engine::LadybirdLab;
        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
        let restricted = restricted || engine == Engine::LadybirdLab;
        let restricted = restricted || engine == Engine::Ladybird;
        let saved = store.is_some();
        let store = store.map(|s| (s, engine));
        let binary = binary.canonicalize()?;
        ensure!(binary.is_file(), "Choose a browser host executable.");
        let (wake, reader) = mpsc::sync_channel(1);
        let hub = Arc::new(Hub {
            delivery: rules::Delivery::new(settings),
            saved,
            native: backend.native(),
            #[cfg(target_os = "linux")]
            seat: (engine == Engine::WebKit).then(Mutex::default),
            can_transfer_files: !restricted,
            #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
            test_files,
            can_capture: !restricted
                && engine != Engine::WebKit
                && cfg!(any(target_os = "linux", target_os = "windows")),
            ..Hub::default()
        });
        let target = hub.clone();
        let done = wake.clone();
        let registered = lifetime::register();
        let worker = thread::Builder::new()
            .name(format!("{}-profile", backend.label()))
            .spawn(move || {
                let _guard = registered;
                while target.routes.lock().unwrap().is_empty()
                    && !target.stop.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(1));
                }
                let result = supervise(&target, reader, done.clone(), backend, &binary, store);
                target.finish(
                    result
                        .err()
                        .map_or_else(|| "The browser session ended.".into(), |e| e.to_string()),
                );
                let _ = done.try_send(());
            })?;
        Ok(Self {
            engine,
            hub,
            worker: Some(worker),
            wake,
            next: 0,
            // The GTK helper hosts a native inspector on its private display.
            // Only the ordinary, file-capable profile receives that permission.
            inspectable: backend.inspectable() || (engine == Engine::WebKit && !restricted),
        })
    }

    fn stop(&self) {
        self.hub.invalidate_views("The browser session ended.");
        let _ = self.wake.try_send(());
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }

    fn running(&self) -> bool {
        self.worker.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn stopped(&self) -> bool {
        self.hub.stopping() || self.hub.retired.load(Ordering::Acquire) || !self.running()
    }

    fn open(
        &mut self,
        url: String,
        size: Size,
        shield: bool,
        linked: bool,
        named: Option<&(SpaceKey, rules::Settings)>,
    ) -> Result<PipeHost> {
        let state = Arc::new(State {
            rules: self.hub.delivery.status.clone(),
            ladybird_tab: self.engine == Engine::Ladybird && !linked,
            #[cfg(target_os = "linux")]
            output: self
                .hub
                .native
                .then(|| NativeOutput::new(size, self.hub.seat.is_some())),
            ..State::default()
        });
        let control = Arc::new(Pending {
            monitor: (self.engine == Engine::Gecko).then(|| gecko::Monitor::new(self.hub.native)),
            ..Pending::default()
        });
        let mut routes = self.hub.routes.lock().unwrap();
        ensure!(!self.stopped(), "The browser session ended.");
        ensure!(
            routes.len() < LIMIT,
            "Close a tab before opening another page."
        );
        self.next = self
            .next
            .checked_add(1)
            .context("The browser session ended.")?;
        let id = ViewId::new(self.next).unwrap();
        if let Some(check) = renderer::Check::for_page(self.engine, id, &url) {
            let _ = self.hub.renderer.set(check);
        }
        if let Some((key, settings)) = named {
            self.hub.delivery.update_space(*key, settings, true);
        }
        routes.insert(
            id,
            Route {
                space: named.map(|(key, _)| *key),
                linked,
                #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                file_fixture: (self.hub.test_files
                    && (url.ends_with("/uploads") || url.ends_with("/files")))
                .then(|| url.clone()),
                open: Some(Opening {
                    phase: Phase::Queued,
                    size,
                    shield,
                    linked,
                    url,
                }),
                state: state.clone(),
                control: control.clone(),
            },
        );
        let _ = self.wake.try_send(());
        #[cfg(target_os = "linux")]
        self.hub.notify();
        Ok(PipeHost {
            once: false,
            engine: Some(match self.engine {
                Engine::Chromium => crate::Engine::Chromium,
                Engine::Gecko => crate::Engine::Gecko,
                Engine::WebKit => crate::Engine::WebKit,
                _ => crate::Engine::Ladybird,
            }),
            state,
            control,
            wake: self.wake.clone(),
            worker: None,
            view: Some(id),
            profile: Some(Arc::downgrade(&self.hub)),
            owner: None,
            size,
            web: true,
            fixed: false,
            #[cfg(target_os = "linux")]
            seated: self.hub.seat.is_some(),
            #[cfg(not(target_os = "linux"))]
            seated: false,
            linked,
            inspectable: self.inspectable && !linked,
            capture: self.hub.can_capture && !linked,
        })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// A Space can be unlocked again while the old process flushes cookies.
// Wait only on the supervisor thread. Never substitute a different profile
// or launch the requested URL after this Space has already closed again.
fn claim_profile(
    store: &Store,
    engine: Engine,
    stop: &AtomicBool,
    wait: Duration,
) -> Result<mellow_sites::Lease> {
    let deadline = Instant::now() + wait;
    claim_after_writer(store, engine, stop, || {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "This engine profile is already open.");
        thread::park_timeout(remaining.min(Duration::from_millis(25)));
        Ok(())
    })
}

fn claim_after_writer(
    store: &Store,
    engine: Engine,
    stop: &AtomicBool,
    mut wait: impl FnMut() -> Result<()>,
) -> Result<mellow_sites::Lease> {
    loop {
        ensure!(!stop.load(Ordering::Acquire), "The browser session ended.");
        if let Some(lease) = store.try_claim(engine)? {
            return Ok(lease);
        }
        wait()?;
    }
}

fn supervise(
    hub: &Arc<Hub>,
    reader: Receiver<()>,
    wake: SyncSender<()>,
    backend: Backend,
    binary: &Path,
    store: Option<(Store, Engine)>,
) -> Result<()> {
    // The writer lock must outlive the entire helper process, including
    // shutdown. Downloads, logs and IPC sockets remain temporary.
    let lease = store
        .map(|(store, engine)| {
            claim_profile(
                &store,
                engine,
                &hub.stop,
                SAVE_GRACE + Duration::from_secs(1),
            )
        })
        .transpose()?;
    let saved_gecko = if matches!(backend, Backend::Gecko { .. }) {
        lease
            .as_ref()
            .map(|l| gecko::Saved::prepare(l.path(), binary))
            .transpose()?
    } else {
        None
    };
    let label = backend.label();
    let saved_chromium = lease.is_some() && matches!(backend, Backend::Chromium { .. });
    let dir = TemporaryHome::new(label)?;
    let staging = dir.path().join("transfers");
    std::fs::create_dir(&staging)?;
    let _ = hub.staging.set(staging);
    let namespace = hub.native.then(gecko::token);
    hub.scheme.start(&wake);
    #[cfg(target_os = "linux")]
    let mut display = if let Some(key) = &namespace {
        let _ = hub.supervisor.set(thread::current());
        let render_node = if matches!(backend, Backend::Gecko { inspector: true }) {
            crate::acceleration::render_node()
        } else {
            None
        };
        Some(mellow_wayland::Profile::attach_with_render_node(
            dir.path(),
            key.clone(),
            render_node,
        )?)
    } else {
        None
    };
    let Connection {
        mut child,
        input,
        output,
    } = hub.delivery.start(
        backend,
        None,
        &hub.stop,
        || {
            #[cfg(target_os = "linux")]
            if let Some(display) = display.as_mut() {
                hub.paint(display)?;
            }
            Ok(())
        },
        |files| {
            Ok(match backend {
                Backend::Gecko { inspector } => gecko::connect(
                    binary,
                    dir.path(),
                    &hub.stop,
                    inspector,
                    gecko::Mode::Profile {
                        namespace: namespace.as_deref(),
                        capture: hub.can_capture,
                        saved: saved_gecko.as_ref(),
                        #[cfg(windows)]
                        graphics: (inspector && hub.can_capture).then_some(&hub.graphics),
                    },
                    files,
                )?,
                Backend::Chromium { .. } => {
                    let mut process =
                        command(binary, dir.path(), None, true, backend.inspectable());
                    #[cfg(target_os = "linux")]
                    super::audio::configure(&mut process, false);
                    process.env("MELLOW_PROFILE", "1");
                    files.context(rules::UNAVAILABLE)?.configure(&mut process);
                    if let Some(lease) = &lease {
                        #[cfg(windows)]
                        mellow_surface::check_windows_chromium_root(lease.path())?;
                        process.env("MELLOW_SITES", lease.path());
                    }
                    #[cfg(any(target_os = "linux", target_os = "windows"))]
                    let connection = hub.chromium(&mut process)?;
                    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                    let connection = Connection::piped(&mut process)?;
                    connection
                }
                #[cfg(target_os = "linux")]
                Backend::WebKit { dedicated, .. } => {
                    let suffix = if dedicated {
                        "-private"
                    } else if hub.can_transfer_files {
                        "-files"
                    } else {
                        ""
                    };
                    let mut process = isolated(binary, dir.path());
                    process
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .env(
                            "MELLOW_MODE",
                            format!("{}{suffix}", mellow_surface::webkit_protocol()),
                        )
                        .env(
                            "MELLOW_WINDOWS",
                            namespace.as_deref().context("Missing WebKit display.")?,
                        )
                        .env("GDK_BACKEND", "wayland")
                        .env("WAYLAND_DISPLAY", "wayland-0")
                        .env("GSK_RENDERER", "cairo")
                        // The private display accepts shared memory buffers. Turning
                        // compositing off entirely results in black fullscreen video.
                        .env("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1")
                        .env("GSETTINGS_BACKEND", "memory")
                        .env("GTK_A11Y", "none");
                    files.context(rules::UNAVAILABLE)?.configure(&mut process);
                    if !dedicated {
                        super::audio::configure(&mut process, false);
                    }
                    if let Some(lease) = &lease {
                        process.env("MELLOW_SITES", lease.path());
                    }
                    Connection::piped(&mut process)?
                }
                #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                Backend::LadybirdProfile { filter, textures } => {
                    let mut process = isolated(binary, dir.path());
                    process
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .env("MELLOW_MODE", "ladybird-profile-2");
                    #[cfg(feature = "audio-tests")]
                    if lease.is_none() && filter.is_none() && super::audio::private_lab() {
                        super::audio::configure(&mut process, false);
                        process.env("MELLOW_LADYBIRD_SOUND_TEST", "1");
                    }
                    if hub.test_files {
                        process.env("MELLOW_DOWNLOAD_FIXTURE", "1");
                    }
                    if let Some(action) = filter {
                        process.env("MELLOW_FILTER", action);
                    }
                    if let Some(lease) = &lease {
                        ensure!(
                            lease.path().starts_with("/tmp")
                                && lease.path().ends_with("ladybird-lab"),
                            "Ladybird profile tests need a separate lab store."
                        );
                        process.env("MELLOW_SITES", lease.path());
                    }
                    if lease.is_none()
                        && filter.is_none()
                        && std::env::var("MELLOW_LADYBIRD_VALIDATE").as_deref() == Ok("1")
                    {
                        process
                            .env("VK_INSTANCE_LAYERS", "VK_LAYER_KHRONOS_validation")
                            .env("VK_LOADER_DEBUG", "layer");
                    }
                    if textures && lease.is_none() && filter.is_none() {
                        hub.graphics_connection(&mut process)?
                    } else {
                        Connection::piped(&mut process)?
                    }
                }
                #[cfg(target_os = "linux")]
                Backend::LadybirdProbe { .. } => unreachable!(),
                #[cfg(feature = "ladybird-guide")]
                Backend::LadybirdGuide => unreachable!(),
                #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
                Backend::LadybirdBrowser => {
                    let mut process = ladybird_command(binary, dir.path(), true);
                    files.context(rules::UNAVAILABLE)?.configure(&mut process);
                    if let Some(lease) = &lease {
                        process.env("MELLOW_SITES", lease.path());
                    }
                    Connection::piped(&mut process)?
                }
                Backend::Unfiltered | Backend::Probe { .. } => unreachable!(),
            })
        },
    )?;
    let target = hub.clone();
    let retire = wake.clone();
    let frames = thread::Builder::new()
        .name(format!("{label}-profiles-in"))
        .spawn(move || target.receive(output, wake))?;
    let target = hub.clone();
    let commands = thread::Builder::new()
        .name(format!("{label}-profiles-out"))
        .spawn(move || target.send(reader, input))?;
    // Never stop a working page because its Space couldn't make a note. The
    // next start then weighs the profiles again and finds this one in use.
    let mut recorded = false;
    let mut record = || {
        if let Some(lease) = lease.as_ref().filter(|_| !recorded)
            && hub.opened.load(Ordering::Acquire)
        {
            recorded = true;
            if let Err(error) = lease.opened_page() {
                eprintln!("Couldn’t record the {label} profile of this Space. {error:#}");
            }
        }
    };
    while !hub.stop.load(Ordering::Acquire) {
        record();
        if hub.delivery.refresh(backend) {
            let _ = retire.try_send(());
        }
        // A stopped camera must never be left running behind a hung view.
        // Returning drops the supervised process tree even on a blocked pipe.
        ensure!(
            !hub.capture.overdue(Instant::now()),
            "The browser stopped {label} because a page didn’t release the camera or microphone."
        );
        if hub.drained() {
            hub.stop.store(true, Ordering::Release);
            let _ = retire.try_send(());
            break;
        }
        let disconnected = frames.is_finished() || commands.is_finished();
        let mut exit = child.try_wait()?;
        if disconnected && exit.is_none() {
            // The profile check can close the pipes just before the OS
            // publishes the exit code. Only wait on a broken connection.
            let deadline = Instant::now() + Duration::from_millis(250);
            while exit.is_none() && !hub.stop.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::park_timeout(Duration::from_millis(10));
                exit = child.try_wait()?;
            }
        }
        if let Some(status) = exit {
            if status.code() == Some(mellow_surface::RULES_UNUSABLE) {
                return Err(hub.delivery.failed());
            }
            if saved_chromium {
                match status.code() {
                    Some(mellow_surface::CHROMIUM_PROFILE_NEWER) => bail!(
                        "This site data needs a newer Chromium version. Update Mellow Next or choose another engine."
                    ),
                    Some(mellow_surface::CHROMIUM_PROFILE_UNVERIFIED) => bail!(
                        "Couldn’t check the Chromium version for this site data. Choose another engine or check the profile files."
                    ),
                    _ => {}
                }
            }
            bail!("{label} stopped ({status}).")
        }
        if let Some(check) = hub.renderer.get() {
            check.sample(&child);
        }
        // A release can race the loop condition above. If the writer
        // just sent Shutdown, still allow the process to flush its store.
        if disconnected {
            if hub.stop.load(Ordering::Acquire) {
                break;
            }
            bail!("The {label} host connection closed.");
        }
        #[cfg(target_os = "linux")]
        if let Some(display) = display.as_mut() {
            hub.paint(display)?;
        }
        thread::park_timeout(Duration::from_millis(100));
    }
    record();
    let grace = if lease.is_some() && !hub.capture.releasing() {
        SAVE_GRACE
    } else {
        Duration::from_millis(600)
    };
    let deadline = Instant::now() + grace;
    while child.try_wait()?.is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    drop(child);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyed_profiles_require_a_live_space_even_in_release_builds() -> Result<()> {
        let mut data = SiteData::keyed(None);
        let id = mellow_model::Id::new_v4();
        let open = |data: &mut SiteData| {
            data.chromium(
                "unused".into(),
                "https://example.test/".into(),
                Size::new(340, 280),
                true,
            )
        };
        assert!(data.set_rules(Default::default(), None).is_err());
        assert!(data.in_space(id, open).is_err());
        let generation = data.set_rules_for(id, Default::default(), Some(false))?;
        assert_eq!(
            generation,
            data.set_rules_for(id, Default::default(), Some(false))?
        );
        assert!(open(&mut data).is_err());
        assert!(!data.in_use());
        data.in_space(id, |_| Ok(()))?;
        assert!(open(&mut data).is_err());
        let first = data.spaces[&id].0;
        data.drop_space(id);
        assert!(data.in_space(id, open).is_err());
        data.set_rules_for(id, Default::default(), None)?;
        assert_ne!(first, data.spaces[&id].0);
        for _ in 1..mellow_surface::MAX_SPACE_KEYS {
            data.set_rules_for(mellow_model::Id::new_v4(), Default::default(), None)?;
        }
        let other = mellow_model::Id::new_v4();
        assert!(data.set_rules_for(other, Default::default(), None).is_err());
        data.drop_space(id);
        data.set_rules_for(other, Default::default(), None)?;
        let _retired = data.retire();
        assert!(open(&mut data).is_err());
        Ok(())
    }

    #[test]
    fn reopening_a_space_waits_for_the_previous_writer_on_its_worker() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::reserve(home.path(), mellow_model::Id::new_v4())?;
        let old = store.claim(Engine::Gecko)?;
        let stop = AtomicBool::new(false);
        let acquire = |wait| claim_profile(&store, Engine::Gecko, &stop, wait);
        assert!(acquire(Duration::ZERO).is_err());
        let next = thread::scope(|scope| {
            let (waiting, blocked) = mpsc::sync_channel(0);
            let (release, retry) = mpsc::sync_channel(0);
            let store = &store;
            let stop = &stop;
            let worker = scope.spawn(move || {
                claim_after_writer(store, Engine::Gecko, stop, || {
                    // Signal only after a real failed claim. A second wait is an
                    // error because the previous writer will already be gone.
                    waiting.send(())?;
                    retry.recv()?;
                    Ok(())
                })
            });
            blocked.recv()?;
            drop(blocked);
            std::fs::write(old.path().join("entry"), b"last write")?;
            drop(old);
            release.send(())?;
            worker.join().unwrap()
        })?;
        assert_eq!(std::fs::read(next.path().join("entry"))?, b"last write");
        drop(next);
        stop.store(true, Ordering::Release);
        assert!(acquire(Duration::ZERO).is_err());
        store.erase()?;
        Ok(())
    }

    /// This only looks at the chosen mode. No page ever opens: the "helper"
    /// is the test runner, which exits on the first unknown argument.
    #[test]
    fn a_protected_space_without_saved_data_never_gets_a_profile_folder() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = || Store::reserve(home.path(), mellow_model::Id::new_v4());
        for (mut profile, saved) in [
            (SiteData::default(), false),
            (SiteData::saved(store()?), true),
            (SiteData::restricted(Some(store()?)), true),
            (SiteData::restricted(None), false),
        ] {
            let restricted = profile.is_restricted();
            let page = profile.chromium(
                std::env::current_exe()?,
                "https://example.test/".into(),
                Size::new(720, 460),
                true,
            )?;
            assert_eq!(page.uses_saved_site_data(), saved);
            assert!(!restricted || !page.can_inspect() && !page.can_request_capture());
        }
        Ok(())
    }

    fn insert(hub: &Hub, id: ViewId) -> (Arc<State>, Arc<Pending>) {
        let state = Arc::new(State::default());
        let control = Arc::new(Pending::default());
        hub.routes.lock().unwrap().insert(
            id,
            Route {
                space: None,
                linked: false,
                #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
                file_fixture: None,
                open: Some(Opening {
                    phase: Phase::Queued,
                    size: Size::new(410, 290),
                    url: "https://water.test".into(),
                    shield: true,
                    linked: false,
                }),
                state: state.clone(),
                control: control.clone(),
            },
        );
        (state, control)
    }

    #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
    #[test]
    fn file_tests_only_accept_their_own_operation_at_their_own_origin() {
        use mellow_surface::{
            DownloadCommand, DownloadEvent, DownloadId, DownloadOffer, UploadEvent, UploadId,
            UploadRequest,
        };
        let hub = Hub::default();
        insert(&hub, ViewId::MIN);
        insert(&hub, ViewId::MAX);
        let mut routes = hub.routes.lock().unwrap();
        let route = routes.get_mut(&ViewId::MIN).unwrap();
        let url = "http://127.0.0.1:8080/uploads";
        route.file_fixture = Some(url.into());
        let upload = |origin: &str| {
            WebEvent::Upload(UploadEvent::Show(UploadRequest {
                id: UploadId::MIN,
                origin: origin.into(),
                multiple: false,
            }))
        };
        let offer = upload("http://127.0.0.1:8080");
        assert_eq!(route.refuse_files(&offer), None);
        assert!(
            route
                .refuse_files(&upload("http://127.0.0.1:8081"))
                .is_some()
        );
        assert_eq!(
            route.refuse_files(&WebEvent::Download(DownloadEvent::Offer(DownloadOffer {
                id: DownloadId::MIN,
                url: url.into(),
                name: "sample.txt".into(),
                bytes: None,
            }))),
            Some(Control::Download(DownloadCommand::Cancel(DownloadId::MIN)))
        );
        let download = |url: &str, bytes| {
            WebEvent::Download(DownloadEvent::Offer(DownloadOffer {
                id: DownloadId::MIN,
                url: url.into(),
                name: "sample.txt".into(),
                bytes,
            }))
        };
        let address = "http://127.0.0.1:8080/file-ticket";
        let ticket = download(address, Some(31));
        assert!(route.refuse_files(&ticket).is_some());
        route.file_fixture = Some("http://127.0.0.1:8080/files".into());
        assert_eq!(route.refuse_files(&ticket), None);
        for unexpected in [
            &offer,
            &download("http://127.0.0.1:8081/file-ticket", Some(31)),
            &download("http://127.0.0.1:8080/file-ticket?other", Some(31)),
            &download(address, None),
            &download(address, Some(16 * 1024 * 1024 + 1)),
        ] {
            assert!(route.refuse_files(unexpected).is_some());
        }
        assert!(routes[&ViewId::MAX].refuse_files(&offer).is_some());
        assert!(routes[&ViewId::MAX].refuse_files(&ticket).is_some());
    }

    #[test]
    fn closing_a_profile_immediately_disables_existing_views() {
        use mellow_surface::{CaptureEvent, CaptureRequest, Devices};

        let hub = Hub::default();
        let id = ViewId::MIN;
        let (first, control) = insert(&hub, id);
        let (other, _) = insert(&hub, ViewId::MAX);
        let frame = || {
            Some(Surface::Pixels(Frame {
                size: Size::new(410, 290),
                pixels: vec![0; 410 * 290 * 4],
            }))
        };
        let grant = CaptureRequest {
            id,
            origin: "https://team.test".into(),
            devices: Devices::Camera,
        };
        hub.capture.observe(id, &CaptureEvent::Asked(grant.clone()));
        assert!(hub.capture.authorize(id, &grant));
        control.push(Control::Web(WebAction::Text("private".into())));
        control.fifo.lock().unwrap().push_back(Message::Private(
            mellow_surface::forms::Command::InspectUsername { ticket: 1 },
        ));
        first.publish(frame());
        other.enqueue(WebEvent::Edited);
        hub.invalidate_views("Closed");
        assert!(
            control
                .fifo
                .lock()
                .unwrap()
                .iter()
                .all(|message| matches!(message, Message::Ordinary(_)))
        );
        // A receiver could have selected either view before shutdown.
        first.enqueue(WebEvent::Edited);
        other.publish(frame());
        assert!(hub.capture.releasing());
        assert!(hub.next().is_empty());
        for state in [first, other] {
            assert!(state.stop.load(Ordering::Acquire));
            assert!(state.events.lock().unwrap().is_empty());
            assert!(state.frame.lock().unwrap().is_none());
            assert_eq!(state.error.lock().unwrap().as_deref(), Some("Closed"));
        }
        hub.finish("Done".into());
        assert!(!hub.capture.releasing());
    }

    // Capture replies before they reach the host. A test can deliver any
    // pending packet first, without a clock, sleep or helper process.
    #[derive(Default)]
    struct Replies(Vec<ProfileReply>);

    impl Replies {
        fn hold(&mut self, id: ViewId, packet: Packet) {
            self.0.push(ProfileReply {
                id,
                packet: Some(packet),
            });
        }

        fn deliver(&mut self, index: usize, hub: &Hub) -> bool {
            let mut bytes = vec![];
            self.0.remove(index).write(&mut bytes).unwrap();
            let (sender, receiver) = mpsc::sync_channel(1);
            assert!(hub.receive(bytes.as_slice(), sender).is_err()); // EOF
            receiver.try_recv().is_ok()
        }
    }

    fn prepared(hub: &Hub, id: ViewId, wake: bool) {
        let mut replies = Replies::default();
        replies.hold(id, Packet::Prepared);
        assert_eq!(replies.deliver(0, hub), wake);
    }

    #[test]
    #[ignore = "requires Node for the Gecko window fixture"]
    fn gecko_waits_for_the_empty_document_before_loading_the_pane() -> Result<()> {
        let hub = Hub::default();
        let mut replies = Replies::default();
        for id in [ViewId::MIN, ViewId::MAX] {
            insert(&hub, id);
            assert_eq!(hub.next(), [ProfileCommand::Prepare(id)]);
            replies.hold(id, Packet::Prepared);
        }
        // A later receipt cannot let the second address overtake the first.
        assert!(replies.deliver(1, &hub));
        assert!(hub.next().is_empty());
        assert!(replies.deliver(0, &hub));
        let commands = hub.next();
        assert_eq!(commands.len(), 2);
        let mut bytes = vec![];
        commands[0].write(&mut bytes)?;
        let status = Command::new("node")
            .arg("../../scripts/tests/gecko-opening.js")
            .arg(String::from_utf8(bytes)?)
            .status()?;
        ensure!(status.success(), "Gecko opened the page out of order");
        Ok(())
    }

    #[test]
    fn opening_progress_follows_the_matching_helper_receipt() {
        use crate::OpeningStatus::*;
        let hub = Hub::default();
        let id = ViewId::MIN;
        let (_, control) = insert(&hub, id);
        assert_eq!(hub.opening_status(id), Some(Queued));
        assert_eq!(hub.next(), [ProfileCommand::Prepare(id)]);
        assert_eq!(hub.opening_status(id), Some(WaitingForHelper));
        prepared(&hub, ViewId::MAX, false);
        assert_eq!(hub.opening_status(id), Some(WaitingForHelper));
        prepared(&hub, id, true);
        assert_eq!(hub.opening_status(id), Some(Prepared));
        assert_eq!(hub.next().len(), 1);
        assert_eq!(hub.opening_status(id), Some(Dispatched));
        control.push(Control::Close);
        assert_eq!(hub.next().len(), 1);
        assert_eq!(hub.opening_status(id), None);
    }

    #[test]
    fn closing_a_tab_while_its_helper_is_suspended_withholds_the_url() {
        let hub = Hub::default();
        let first = ViewId::MIN;
        let second = ViewId::MAX;
        let (state, input) = insert(&hub, first);
        input.push(Control::Web(WebAction::Text("draft".into())));
        prepared(&hub, first, false);
        assert_eq!(hub.next(), [ProfileCommand::Prepare(first)]);
        assert!(hub.next().is_empty());
        insert(&hub, second);
        assert_eq!(hub.next(), [ProfileCommand::Prepare(second)]);
        prepared(&hub, second, true);
        // Even with a reordered reply, open handles stay monotonic.
        assert!(hub.next().is_empty());
        state.stop.store(true, Ordering::Release);
        input.push(Control::Close);
        assert!(matches!(hub.next().as_slice(),
            [ProfileCommand::Open { id, .. }] if *id == second));
        prepared(&hub, first, false);
        prepared(&hub, second, false);
        assert!(hub.next().is_empty());
        assert_eq!(hub.routes.lock().unwrap().len(), 1);
    }

    #[test]
    fn cancellation_after_readiness_still_prevents_dispatch() {
        let hub = Hub::default();
        let id = ViewId::MIN;
        let (state, _) = insert(&hub, id);
        assert_eq!(hub.next(), [ProfileCommand::Prepare(id)]);
        prepared(&hub, id, true);
        state.stop.store(true, Ordering::Release);
        assert!(hub.next().is_empty());
        assert!(hub.routes.lock().unwrap().is_empty());
    }

    #[test]
    fn a_slow_new_view_does_not_hold_up_existing_views() {
        let hub = Hub::default();
        let a = ViewId::MIN;
        let b = ViewId::MAX;
        let (_, control) = insert(&hub, a);
        assert_eq!(hub.next(), [ProfileCommand::Prepare(a)]);
        prepared(&hub, a, true);
        assert!(matches!(hub.next().as_slice(), [ProfileCommand::Open { id, .. }] if *id == a));
        insert(&hub, b);
        assert_eq!(hub.next(), [ProfileCommand::Prepare(b)]);
        control.push(Control::Freeze(true));
        assert_eq!(
            hub.next(),
            [ProfileCommand::Send {
                id: a,
                command: Control::Freeze(true)
            }]
        );
        assert!(hub.next().is_empty());
    }

    #[test]
    fn one_input_per_view_keeps_other_tabs_responsive() {
        let hub = Hub::default();
        let a = ViewId::MIN;
        let b = ViewId::MAX;
        let (_, east) = insert(&hub, a);
        let (_, west) = insert(&hub, b);
        for n in 0..250 {
            east.push(Control::Input(Input::Key(n, true)));
        }
        west.push(Control::Freeze(true));
        assert_eq!(
            hub.next(),
            [ProfileCommand::Prepare(a), ProfileCommand::Prepare(b)]
        );
        prepared(&hub, a, true);
        prepared(&hub, b, true);
        assert!(matches!(hub.next().as_slice(),
            [ProfileCommand::Open{id:x,..},ProfileCommand::Open{id:y,..}] if *x==a && *y==b));
        assert_eq!(
            hub.next(),
            vec![
                ProfileCommand::Send {
                    id: a,
                    command: Control::Input(Input::Key(0, true))
                },
                ProfileCommand::Send {
                    id: b,
                    command: Control::Freeze(true)
                }
            ]
        );
        east.push(Control::Close);
        assert_eq!(
            hub.next(),
            vec![ProfileCommand::Send {
                id: a,
                command: Control::Close
            }]
        );
        assert!(hub.next().is_empty());
        assert_eq!(hub.routes.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_event_flood_or_late_reply_cannot_retire_a_sibling() {
        let hub = Hub::default();
        let (one, _) = insert(&hub, ViewId::MIN);
        let (two, _) = insert(&hub, ViewId::MAX);
        assert_eq!(hub.next().len(), 2);
        prepared(&hub, ViewId::MIN, true);
        prepared(&hub, ViewId::MAX, true);
        assert_eq!(hub.next().len(), 2);
        let mut bytes = vec![];
        for _ in 0..600 {
            ProfileReply {
                id: ViewId::MIN,
                packet: Some(Packet::Event(WebEvent::Edited)),
            }
            .write(&mut bytes)
            .unwrap();
        }
        for id in [ViewId::new(37).unwrap(), ViewId::MAX] {
            ProfileReply {
                id,
                packet: Some(Packet::Event(WebEvent::RulesApplied(7))),
            }
            .write(&mut bytes)
            .unwrap();
        }
        let (wake, reader) = mpsc::sync_channel(1);
        assert!(hub.receive(bytes.as_slice(), wake).is_err()); // EOF
        reader.try_recv().unwrap();
        assert_eq!(
            hub.next(),
            vec![ProfileCommand::Send {
                id: ViewId::MIN,
                command: Control::Close
            }]
        );
        assert!(one.stop.load(Ordering::Acquire));
        assert_eq!(one.events.lock().unwrap().len(), 512);
        assert!(!two.stop.load(Ordering::Acquire));
        assert_eq!(*two.events.lock().unwrap(), vec![WebEvent::RulesApplied(7)]);
    }

    #[test]
    fn only_a_stalled_browser_retires_the_profile_after_the_last_client_leaves() {
        let hub = Hub::default();
        let (first, _) = insert(&hub, ViewId::MIN);
        let (sibling, _) = insert(&hub, ViewId::MAX);
        *hub.last_heartbeat.lock().unwrap() = Some(Instant::now());
        assert!(!hub.restart_stalled(ViewId::MIN));
        *hub.last_heartbeat.lock().unwrap() = Some(Instant::now() - Duration::from_secs(8));
        assert!(hub.restart_stalled(ViewId::MIN));
        assert!(!hub.drained());
        first.stop.store(true, Ordering::Release);
        assert!(!hub.drained());
        sibling.stop.store(true, Ordering::Release);
        assert!(hub.drained());
    }

    #[test]
    fn only_a_live_sibling_prevents_reopening_the_saved_profile() {
        for active in [true, false] {
            let hub = Hub {
                saved: true,
                ..Hub::default()
            };
            let (current, _) = insert(&hub, ViewId::MIN);
            let (sibling, _) = insert(&hub, ViewId::MAX);
            sibling.stop.store(!active, Ordering::Release);
            assert_eq!(hub.restart_stalled(ViewId::MIN), active);
            assert_eq!(hub.stopping(), !active);
            assert_eq!(hub.retired.load(Ordering::Acquire), active);
            assert!(!current.stop.load(Ordering::Acquire));
            assert_eq!(sibling.stop.load(Ordering::Acquire), !active);
        }
    }

    #[test]
    fn resuming_needs_a_live_owner_that_has_answered_since_the_stall() {
        for active in [true, false] {
            let hub = Hub {
                saved: true,
                ..Hub::default()
            };
            let (current, _) = insert(&hub, ViewId::MIN);
            let (sibling, _) = insert(&hub, ViewId::MAX);
            assert!(hub.restart_stalled(ViewId::MIN));
            current.stop.store(true, Ordering::Release);
            assert!(matches!(hub.resume_saved(), SavedProfile::Busy));
            sibling.stop.store(!active, Ordering::Release);
            *hub.last_heartbeat.lock().unwrap() = Some(Instant::now());
            if active {
                assert!(matches!(hub.resume_saved(), SavedProfile::Ready));
                sibling.stop.store(true, Ordering::Release);
                assert!(!hub.drained());
            } else {
                assert!(matches!(hub.resume_saved(), SavedProfile::Gone));
                assert!(hub.drained());
            }
        }
    }

    #[test]
    fn retiring_an_unopened_tab_makes_no_request() {
        let hub = Hub::default();
        let (one, queue) = insert(&hub, ViewId::MIN);
        one.stop.store(true, Ordering::Release);
        queue.push(Control::Close);
        assert!(hub.next().is_empty());
        assert!(hub.routes.lock().unwrap().is_empty());
    }
}
