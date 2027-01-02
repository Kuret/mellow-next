#[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
mod apple;
#[cfg(target_os = "macos")]
mod apple_cleanup;
#[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
pub use apple::{Storage, check_webkit_tabs};
#[cfg(target_os = "macos")]
pub use apple_cleanup::remove_named;
#[cfg(not(all(target_os = "macos", feature = "mac-webkit-tabs")))]
pub use mellow_host::SiteData as Storage;
#[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
pub use webkit::cookies::finish_cookie_writes;

#[cfg(any(test, all(target_os = "macos", feature = "mac-webkit-tabs")))]
mod native;

pub mod blocking;
mod capture;
pub mod comparison;
pub use capture::{Capture, CaptureStage};
mod dialog;
mod download;
mod health;
mod holding;
pub use download::{Download, Publication};
mod inspector;
mod login;
mod passwords;
pub use login::SignIn;
mod profile;
pub use profile::Profile;
mod reader;
mod switching;
mod text;
pub use text::TextFocus;
mod upload;
#[cfg(any(test, all(target_os = "macos", feature = "native-webkit")))]
mod webkit;
use crate::document::{Change, Document};
use blocking::Blocking;
use gpui::{App, Bounds, CursorStyle, Pixels, Point, RenderImage, px};
use image::{Frame, RgbaImage};
use mellow_host::{Host, Input, Pointer, Size, WebAction, WebEvent};
use mellow_session::{Row, Session, Visit};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

// A remote close can beat the next renderer callback. Protect an edit while
// it's in flight, but only a trusted edit event can mark a document dirty.
#[derive(Default)]
struct PendingInput(Option<Instant>);

impl PendingInput {
    fn send(&mut self, action: &WebAction, now: Instant) {
        use mellow_host::Edit;
        let possible = match action {
            WebAction::Key {
                down: true,
                code,
                text,
                ..
            } => matches!(*code, 8 | 46) || text.chars().any(|c| !c.is_control()),
            WebAction::Text(text) | WebAction::Paste(text) | WebAction::CommitComposition(text) => {
                !text.is_empty()
            }
            WebAction::Compose { .. } | WebAction::FinishComposition => true,
            WebAction::Edit(Edit::Cut | Edit::Undo | Edit::Redo) => true,
            _ => false,
        };
        if possible {
            self.0 = Some(now + Duration::from_millis(250));
        }
    }

    fn active(&self, now: Instant) -> bool {
        self.0.is_some_and(|until| now < until)
    }
}

pub struct Page {
    pending_input: PendingInput,
    pub document: Document,
    context: Arc<()>,
    // A history edit cancels a fill, but keeps the same isolated submit listener.
    submission_document: Arc<()>,
    sign_in: login::Guard,
    text_focus: TextFocus,
    capture: Option<Capture>,
    question: Option<dialog::Question>,
    upload: Option<upload::Selection>,
    pub download: Option<Download>,
    pub attachment: Option<u64>,
    pub image: Option<Arc<RenderImage>>,
    #[cfg(target_os = "linux")]
    texture: Option<gpui_renderer_wgpu::external::Registration>,
    #[cfg(target_os = "windows")]
    texture: Option<gpui_renderer_d3d11::external::Registration>,
    pub failure: Option<String>,
    pub cursor: CursorStyle,
    pub window_grip: Option<(u16, u16)>,
    pub hover: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
    pub blocking: Blocking,
    muted: bool,
    pub matches: (u32, u32),
    pub touched: Instant,
    pub zoom: u16,
    pub selection: String,
    pub bounds: Bounds<Pixels>,
    pub visible: bool,
    pub fullscreen: Option<Instant>,
    pub engine: &'static str,
    preview: bool,
    restricted: bool,
    version: String,
    // Helpers do not agree on an initial keyboard focus. Always send the
    // first actual state, including for a tab that starts in front.
    focused: Option<bool>,
    pub char_key: Option<(u16, u32)>,
    size: Size,
    host: Option<Box<dyn Host>>,
    #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
    native: Option<apple::Tab>,
    inspector: inspector::Inspector,
    reader: reader::Reader,
    health: health::Health,
    started: Instant,
    replacement: Option<switching::Switch>,
    declined: switching::Declined,
    /// Engine events from the first one that needs the session writer, in
    /// arrival order, while that writer is busy. They leave with the page.
    held: holding::Held,
    /// A reconcile was put off and has to follow the replay.
    stale: bool,
}

/// Tied to one live document, including same-URL reloads. A menu owns
/// no renderer, and logging an action must not include the destination.
pub struct PageLink {
    document: std::sync::Weak<()>,
    pub url: String,
}

impl std::fmt::Debug for PageLink {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("PageLink")
    }
}

/// An external password manager can return focus long after a tab changed.
/// Keep only the origin shown for review and a weak identity for this
/// document. Two visits to the same URL are distinct input destinations.
#[derive(Clone)]
pub struct LoginTarget {
    document: std::sync::Weak<()>,
    pub origin: String,
}

impl LoginTarget {
    fn new(context: &Arc<()>, origin: String) -> Self {
        Self {
            document: Arc::downgrade(context),
            origin,
        }
    }

    fn matches(&self, context: &Arc<()>, origin: &str) -> bool {
        self.document.ptr_eq(&Arc::downgrade(context)) && self.origin == origin
    }
}

impl std::fmt::Debug for LoginTarget {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("LoginTarget")
    }
}

/// A slow laptop can need several times the 6.5 s of a fast one.
const PREPARE_LIMIT: Duration = Duration::from_secs(60);

pub enum Signal {
    Open(Arc<PageLink>, bool),
    Icon(String, Arc<RenderImage>),
    Context {
        link: Arc<PageLink>,
        x: i32,
        y: i32,
        editable: bool,
        selection: bool,
    },
    Refused,
    /// Whether the helper confirmed the new rules or stayed silent.
    RulesReady(bool),
    InputInterrupted,
    SoundFailed,
    AddressNotSaved,
    InspectorFailed,
    DownloadOffered,
    Saving(Publication),
    DownloadFailed(&'static str),
    SwitchInterrupted,
    SwitchFailed(&'static str),
    Preserve(Box<Page>),
}

pub fn image(width: u32, height: u32, bytes: Vec<u8>) -> Option<Arc<RenderImage>> {
    // GPUI's RenderImage stores BGRA data, including on the Windows D3D renderer.
    let pixels = RgbaImage::from_raw(width, height, bytes)?;
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

fn cursor(pointer: Pointer) -> CursorStyle {
    match pointer {
        Pointer::Hand => CursorStyle::PointingHand,
        Pointer::Text => CursorStyle::IBeam,
        Pointer::Cross => CursorStyle::Crosshair,
        Pointer::Grab => CursorStyle::OpenHand,
        Pointer::Grabbing => CursorStyle::ClosedHand,
        Pointer::Horizontal => CursorStyle::ResizeLeftRight,
        Pointer::Vertical => CursorStyle::ResizeUpDown,
        Pointer::Forbidden => CursorStyle::OperationNotAllowed,
        _ => CursorStyle::Arrow,
    }
}

fn describe_failure(engine: &str, code: i32) -> String {
    if matches!(engine, "Gecko" | "WebKit" | "Ladybird") {
        return format!("{engine} couldn’t load this page. Check the address and your connection.");
    }
    match code {
        -299..=-200 => "The site’s certificate is invalid.",
        -106 => "Check your internet connection.",
        -105 => "Couldn’t find this site. Check the address.",
        -102 => "This site refused the connection.",
        -118 | -7 => "The site took too long to respond.",
        -310 => "The site redirected too many times.",
        _ => return format!("Chromium couldn’t load this page ({code})."),
    }
    .into()
}

/// Only the preference crosses the wire. An unavailable adapter cannot
/// change another device's choice or replace a tab on a live remote peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Adapters(u8);
impl Adapters {
    const CHROMIUM: u8 = 1;
    const GECKO: u8 = 2;
    const WEBKIT: u8 = 4;
    // The local guide accepts only fixtures. Never choose that process
    // by inspecting a regular tab's address or a synced engine name.
    const GUIDE: u8 = 8;
    const LADYBIRD: u8 = 16;
    const NAMES: &'static [(u8, &'static str)] = &[
        (Self::CHROMIUM, "Chromium"),
        (Self::GECKO, "Gecko"),
        (Self::WEBKIT, "WebKit"),
        (Self::GUIDE | Self::LADYBIRD, "Ladybird"),
    ];

    pub fn installed() -> Self {
        let mut adapters = Self(0);
        if mellow_host::chromium().is_some_and(|c| c.configured()) {
            adapters.0 |= Self::CHROMIUM;
        }
        if mellow_host::gecko_helper().is_some_and(|p| p.is_file()) {
            adapters.0 |= Self::GECKO;
        }
        if mellow_host::webkit_helper().is_some() {
            adapters.0 |= Self::WEBKIT;
        }
        if mellow_host::ladybird_browser_helper().is_some() {
            adapters.0 |= Self::LADYBIRD;
        }
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if apple::available() {
            adapters.0 |= Self::WEBKIT;
        }
        adapters
    }

    pub fn for_tabs(self, restricted: bool) -> Self {
        let mut enabled = self.0 & !Self::GUIDE;
        if restricted {
            enabled &= !Self::LADYBIRD;
        }
        Self(enabled)
    }

    pub fn guide(self) -> bool {
        self.0 & Self::GUIDE != 0
    }

    pub fn for_comparison(self, _url: &str, private: bool) -> Self {
        // A named store never opts a private comparison into WKWebView.
        // The comparison has its own disposable, origin-pinned policy.
        #[cfg(all(target_os = "macos", feature = "mac-webkit"))]
        let candidates = if !private && comparison::allows_webkit(_url) {
            Self(self.0 | Self::WEBKIT)
        } else {
            Self(self.0 & !Self::WEBKIT)
        };
        #[cfg(not(all(target_os = "macos", feature = "mac-webkit")))]
        let candidates = self;
        if private {
            return candidates.for_tabs(true);
        }
        #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
        if mellow_host::ladybird_fixture(_url).is_some() {
            return Self((self.0 & !Self::LADYBIRD) | Self::GUIDE);
        }
        candidates
    }

    // Only the guide entry point opts in. A URL alone (including one
    // received from another device) can never enable this helper.
    #[cfg(feature = "ladybird-guide")]
    pub fn for_guide(self) -> Self {
        let mut enabled = (self.0 & !Self::LADYBIRD) | Self::GUIDE;
        if cfg!(target_os = "macos") {
            enabled |= Self::WEBKIT;
        }
        Self(enabled)
    }

    pub fn supports(self, name: &str) -> bool {
        self.available().any(|e| e == name)
    }

    pub fn available(self) -> impl Iterator<Item = &'static str> {
        Self::NAMES
            .iter()
            .filter_map(move |&(bit, name)| (self.0 & bit != 0).then_some(name))
    }

    /// The comparison layout has room for four panes. Show the largest
    /// possible sets first, then smaller groups in menu order.
    pub fn comparisons(self) -> Vec<Self> {
        let mut choices = Vec::new();
        let mut subset = self.0;
        while subset != 0 {
            if (2..=4).contains(&subset.count_ones()) {
                choices.push(Self(subset));
            }
            subset = (subset - 1) & self.0;
        }
        choices.sort_by_key(|set| (std::cmp::Reverse(set.0.count_ones()), set.0));
        choices
    }

    #[cfg(any(
        all(target_os = "linux", feature = "ladybird-site"),
        feature = "ladybird-guide",
        feature = "mac-webkit"
    ))]
    pub fn fixture_group(self, list: &str, required: &str) -> Option<(Self, usize)> {
        let names = list.split(',').collect::<Vec<_>>();
        if !names.contains(&required) {
            return None;
        }
        let group = self.comparisons().into_iter().find(|group| {
            group.available().count() == names.len()
                && group.available().all(|n| names.contains(&n))
        })?;
        let leader = group.available().position(|n| n == names[0])?;
        Some((group, leader))
    }

    pub fn resolve(self, requested: &str) -> &'static str {
        self.available()
            .find(|&name| name == requested)
            .or_else(|| self.available().find(|&name| name != "Ladybird"))
            .unwrap_or("Chromium")
    }

    /// The platform fallback only picks an engine for a new page. A live
    /// page stays in its engine when the preference names one that isn't
    /// installed here.
    pub fn resolve_live(self, requested: &str, current: &'static str) -> &'static str {
        if requested == "Inherit" || self.supports(requested) {
            self.resolve(requested)
        } else {
            current
        }
    }
}

// Each browser test supplies a fresh port inside its private network.
// Keep this independent of saved, synced and Preview engine choices.
#[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
fn ladybird_fixture(url: &str) -> bool {
    std::env::var("MELLOW_LADYBIRD_SITE_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
        .is_some_and(|port| ladybird_site(url, port))
}

#[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
fn ladybird_site(url: &str, port: std::num::NonZeroU16) -> bool {
    if cfg!(feature = "ladybird-audio-test") {
        return url == format!("http://127.0.0.1:{port}/tone-a");
    }
    matches!(
        url.strip_prefix(&format!("https://127.0.0.1:{port}")),
        Some("/field-check" | "/field-check?save")
    ) || matches!(
        url.strip_prefix(&format!("http://127.0.0.1:{port}")),
        Some("/lookout" | "/preedit" | "/animation" | "/reader")
    )
}

impl Page {
    pub fn open(
        row: &Row,
        bounds: Bounds<Pixels>,
        scale: f32,
        core: &Session,
        profile: Profile<'_>,
    ) -> Self {
        let visit = Visit {
            id: row.id.clone(),
            url: row.url.clone(),
            navigation_id: row.navigation_id.clone(),
        };
        Self::spawn(
            Document::new(visit, row.title.clone()),
            &row.requested,
            bounds,
            scale,
            (profile.storage.is_restricted() == core.is_protected()).then_some(profile),
            #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
            !core.is_isolated(),
        )
    }

    pub fn preview(
        dest: mellow_address::Destination,
        requested: &str,
        bounds: Bounds<Pixels>,
        scale: f32,
    ) -> Self {
        Self::spawn(
            Document::preview(dest),
            requested,
            bounds,
            scale,
            None,
            #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
            false,
        )
    }

    pub fn detached_address(&self) -> Option<&str> {
        (self.document.detached()
            && !self.document.private_result
            && !self.loading
            && !self.crashed()
            && self.failure.is_none())
        .then_some(self.document.url.as_str())
    }

    fn spawn(
        document: Document,
        requested: &str,
        bounds: Bounds<Pixels>,
        scale: f32,
        profile: Option<Profile<'_>>,
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))] ordinary: bool,
    ) -> Self {
        let size = viewport(bounds).scaled(scale);
        let restricted = profile.as_ref().is_none_or(|p| p.storage.is_restricted());
        let engine = Adapters::installed()
            .for_tabs(restricted)
            .resolve(requested);
        #[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
        let engine = if profile.is_some() && ladybird_fixture(&document.url) {
            "Ladybird"
        } else {
            engine
        };
        let chromium = (engine == "Chromium").then(mellow_host::chromium).flatten();
        let path = match engine {
            "Gecko" => mellow_host::gecko_helper(),
            "WebKit" => mellow_host::webkit_helper(),
            #[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
            "Ladybird" if ladybird_fixture(&document.url) => {
                std::env::var_os("MELLOW_LADYBIRD").map(std::path::PathBuf::from)
            }
            "Ladybird" => mellow_host::ladybird_browser_helper(),
            _ => chromium.as_ref().map(|chromium| chromium.path.clone()),
        };
        let launch = |profile: Option<Profile<'_>>| {
            path
            .filter(|path| path.is_file())
            .ok_or_else(|| {
                format!(
                    "The {engine} helper is missing. Open Mellow Next from the extracted browser folder."
                )
            })
            .and_then(|path| {
                let url = document.url.clone();
                match profile {
                    Some(profile) => profile.open(|data| match engine {
                        #[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
                        "Ladybird" if ladybird_fixture(&url) => {
                            data.ladybird_probe(path, url, size)
                        }
                        #[cfg(all(
                            feature = "windows-ladybird",
                            any(windows, target_os = "linux")
                        ))]
                        "Ladybird" => data.ladybird(path, url, size),
                        "Gecko" => data.gecko(path, url, size),
                        #[cfg(target_os = "linux")]
                        "WebKit" => data.webkit(path, url, size, true),
                        "Chromium" if let Some(chromium) = &chromium => {
                            data.open_chromium(chromium, url, size)
                        }
                        _ => Err(anyhow::anyhow!("This engine is unavailable on this device.")),
                    }),
                    None => match engine {
                        "Gecko" => mellow_host::browse_gecko(path, url, size),
                        #[cfg(target_os = "linux")]
                        "WebKit" => mellow_host::browse_webkit(path, url, size),
                        "Chromium" => mellow_host::browse(path, url, size, true),
                        _ => Err(anyhow::anyhow!("This engine is unavailable on this device.")),
                    },
                }
                .map_err(|e| e.to_string())
            })
        };
        #[cfg(not(all(target_os = "macos", feature = "mac-webkit-tabs")))]
        let result = launch(profile);
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        let (result, native) = if engine == "WebKit" {
            let mut temporary = Storage::default();
            let space = profile.as_ref().and_then(|profile| profile.space);
            let owner = profile.map_or(&mut temporary, |profile| profile.storage);
            match apple::Tab::open_in(owner, space, &document.url, bounds, ordinary) {
                Ok((tab, host)) => (Ok(host), Some(tab)),
                Err(error) => (Err(error.to_string()), None),
            }
        } else {
            (launch(profile), None)
        };
        #[allow(unused_mut)]
        let mut page = Self::assemble(document, engine, bounds, size, restricted, result);
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        {
            page.native = native;
        }
        page
    }

    /// A page around a host that is already running. The window tests use
    /// one without an engine.
    pub fn attach(
        row: &Row,
        engine: &'static str,
        bounds: Bounds<Pixels>,
        scale: f32,
        host: Result<Box<dyn Host>, String>,
    ) -> Self {
        let visit = Visit {
            id: row.id.clone(),
            url: row.url.clone(),
            navigation_id: row.navigation_id.clone(),
        };
        let document = Document::new(visit, row.title.clone());
        let size = viewport(bounds).scaled(scale);
        Self::assemble(document, engine, bounds, size, false, host)
    }

    /// Open one page without any rules, after the owner confirmed it. It runs
    /// in a temporary helper of its own and can’t go anywhere else.
    pub fn open_unfiltered(row: &Row, bounds: Bounds<Pixels>, scale: f32) -> Self {
        let size = viewport(bounds).scaled(scale);
        let host = mellow_host::browse_unfiltered_once(row.url.clone(), size)
            .map_err(|error| error.to_string());
        let mut page = Self::attach(row, "Chromium", bounds, scale, host);
        page.blocking.unfiltered = page
            .host
            .as_ref()
            .is_some_and(|host| host.unfiltered_once());
        page
    }

    /// The engine still waits for its rules and has asked the site nothing.
    /// The first WebKit start on a device compiles the lists for that.
    fn waits_for_rules(&self) -> bool {
        use mellow_host::OpeningStatus::{Queued, WaitingForHelper};
        self.loading
            && self.host.as_ref().is_some_and(|host| {
                !host.rules_unusable()
                    && matches!(host.opening_status(), Some(Queued | WaitingForHelper))
            })
    }

    /// Worth saying so. A start with ready rules is long past this.
    pub fn preparing(&self) -> bool {
        self.started.elapsed() > Duration::from_secs(1) && self.waits_for_rules()
    }

    /// Back to the document that a stopped address was opened from.
    pub fn leave_stopped(&mut self) {
        if self.blocking.stopped.take().is_some() {
            self.failure = None;
        }
    }

    fn assemble(
        document: Document,
        engine: &'static str,
        bounds: Bounds<Pixels>,
        size: Size,
        restricted: bool,
        result: Result<Box<dyn Host>, String>,
    ) -> Self {
        let (host, failure) = match result {
            Ok(host) => (Some(host), None),
            Err(message) => (None, Some(message)),
        };
        Self {
            preview: document.detached(),
            restricted,
            text_focus: TextFocus::default(),
            sign_in: login::Guard::default(),
            pending_input: PendingInput::default(),
            capture: None,
            question: None,
            upload: None,
            download: None,
            attachment: None,
            document,
            image: None,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            texture: None,
            failure,
            cursor: CursorStyle::Arrow,
            window_grip: None,
            hover: String::new(),
            selection: String::new(),
            loading: host.is_some(),
            back: false,
            forward: false,
            blocking: Blocking::default(),
            muted: false,
            matches: (0, 0),
            touched: Instant::now(),
            zoom: 100,
            bounds,
            host,
            #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
            native: None,
            inspector: Default::default(),
            reader: Default::default(),
            visible: true,
            fullscreen: None,
            focused: None,
            char_key: None,
            size,
            started: Instant::now(),
            context: Arc::new(()),
            submission_document: Arc::new(()),
            health: health::Health::default(),
            replacement: None,
            declined: Default::default(),
            held: Default::default(),
            stale: false,
            engine,
            version: String::new(),
        }
    }

    fn link(&self, url: &str) -> Arc<PageLink> {
        Arc::new(PageLink {
            document: Arc::downgrade(&self.context),
            url: mellow_address::page(url).map(|p| p.url).unwrap_or_default(),
        })
    }

    pub fn owns_link(&self, link: &PageLink) -> bool {
        self.visible
            && !self.crashed()
            && self.switching().is_none()
            && link.document.ptr_eq(&Arc::downgrade(&self.context))
    }

    fn review_origin(&self) -> Option<String> {
        if !self.accepts_page_request()
            || self.loading
            || self.stalled().is_some()
            || self.replacement.is_some()
            || self.inspector.active()
            || self.attachment.is_some()
            || self.download.is_some()
            || self.upload.is_some()
            || self.question.is_some()
        {
            return None;
        }
        mellow_host::capture_origin(&self.document.url)
    }

    fn login_origin(&self) -> Option<String> {
        if !matches!(self.engine, "Chromium" | "Gecko")
            || self.document.private_result
            || self.fullscreen.is_some()
            || self.capture.is_some()
        {
            return None;
        }
        self.review_origin()
    }

    pub fn login_target(&self) -> Option<LoginTarget> {
        Some(LoginTarget::new(&self.context, self.login_origin()?))
    }

    /// An unloaded sidebar row, an error screen or a provisional navigation
    /// cannot speak for the origin of a live document.
    pub fn site_origin(&self) -> Option<String> {
        if self.loading {
            return None;
        }
        self.committed_origin()
    }

    /// The loading indicator can reflect a subframe or late resource.
    /// Fullscreen belongs to the committed top-level document until its
    /// replacement commits, fails, or the renderer exits fullscreen.
    pub fn fullscreen_origin(&self) -> Option<String> {
        self.fullscreen?;
        self.committed_origin()
    }

    fn committed_origin(&self) -> Option<String> {
        (self.document.has_committed() && self.failure.is_none() && self.host.is_some())
            .then(|| mellow_address::dialog_origin(&self.document.url))
            .flatten()
    }

    pub fn uses_temporary_site_data(&self) -> bool {
        !self.preview
            && self
                .host
                .as_ref()
                .is_some_and(|host| !host.uses_saved_site_data())
    }

    #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
    pub fn native_view(&self, w: &mut gpui::Window, cx: &mut App) -> Option<gpui::NativeView> {
        self.native.as_ref()?.mount(w, cx)
    }

    fn native_painted(&self) -> bool {
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        {
            self.native.as_ref().is_some_and(apple::Tab::painted)
        }
        #[cfg(not(all(target_os = "macos", feature = "mac-webkit-tabs")))]
        false
    }

    fn advance_native(&mut self) {
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if let Some(tab) = &mut self.native {
            tab.advance(self.bounds);
        }
    }

    #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
    pub fn native_gesture(&mut self) {
        self.keep_current();
        self.document.local_action();
        self.touched = Instant::now();
    }

    pub fn engine_label(&self) -> String {
        if self.version.is_empty() {
            self.engine.to_owned()
        } else {
            format!("{} {}", self.engine, self.version)
        }
    }

    pub fn text_focus(&self) -> Option<&TextFocus> {
        (self.visible
            && self.focused == Some(true)
            && self.host.is_some()
            && self.stalled().is_none()
            && !self.tools_focused()
            && self.question.is_none()
            && self.upload.is_none())
        .then_some(&self.text_focus)
    }

    pub fn cancel_composition(&self, session: &std::sync::Weak<()>) {
        if self.text_focus.session().ptr_eq(session)
            && let Some(host) = &self.host
        {
            host.web(WebAction::CancelComposition);
        }
    }

    pub fn guard_edits(&self) -> bool {
        self.document.dirty
            || self.document.address_unsaved()
            || !self.held.events.is_empty()
            || self.host.as_ref().is_some_and(|host| {
                host.has_pending_edit() || self.pending_input.active(Instant::now())
            })
    }

    pub fn needs_recovery(&self) -> bool {
        self.guard_edits() || self.document.private_result
    }

    pub fn can_evict(&self) -> bool {
        self.download.is_none()
            && self.capture.is_none()
            && self.switching().is_none()
            && !self.needs_recovery()
            && (!self.document.detached() || self.document.was_replaced())
    }

    /// A held address or edit has to reach the document before a peer
    /// change can replace it.
    pub fn reconcile(&mut self, core: &Session) -> Change {
        if !self.held.events.is_empty() {
            self.stale = true;
            return Change::Unchanged;
        }
        match self.document.reconcile(core) {
            Change::Retire if self.document.detached() && self.guard_edits() => Change::Preserve,
            change => change,
        }
    }

    pub fn stalled(&self) -> Option<Instant> {
        self.host.as_ref()?;
        self.health.stalled()
    }

    pub fn retire_stalled_session(&self) -> bool {
        self.stalled().is_some()
            && self
                .host
                .as_ref()
                .is_some_and(|host| host.restart_stalled())
    }

    /// True once after a reconcile was put off, so the caller repeats it.
    pub fn reconcile_due(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    fn accepts_page_request(&self) -> bool {
        self.visible
            && !self.preview
            && self.failure.is_none()
            && self.host.is_some()
            && !self.document.detached()
            && self.document.has_committed()
    }
    pub fn crashed(&self) -> bool {
        self.host.is_none()
    }
    pub fn leave_fullscreen(&mut self) {
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if let Some(tab) = self.native.as_ref() {
            tab.leave_fullscreen();
        }
        if self.fullscreen.take().is_some()
            && let Some(host) = &self.host
        {
            host.web(WebAction::ExitFullscreen);
        }
    }

    pub fn hide(&mut self) {
        self.display(false, false, self.bounds, None);
    }

    pub fn display(
        &mut self,
        visible: bool,
        focused: bool,
        bounds: Bounds<Pixels>,
        scale: Option<f32>,
    ) {
        if !visible {
            self.read_page(false);
            self.leave_fullscreen();
        }
        if let Some(replacement) = self.replacement.as_mut() {
            replacement.resize(visible, bounds, scale);
        }
        if !visible || !focused || self.document.detached() {
            self.cancel_dialog();
        }
        if !visible || self.document.detached() {
            self.decline_capture();
            self.cancel_upload();
            self.close_inspector();
            if self.download.as_ref().is_some_and(Download::offered) {
                self.drop_download();
            }
        }
        let Some(host) = &mut self.host else { return };
        if visible {
            self.bounds = bounds;
            if let Some(size) = scale.map(|s| viewport(bounds).scaled(s))
                && size != self.size
            {
                self.size = size;
                host.send(Input::Resize(size));
            }
        }
        if self.visible != visible {
            if !visible {
                self.health.pause();
                self.hover.clear();
            }
            #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
            if let Some(tab) = self.native.as_mut() {
                // A Space swap can park the entire page before its next poll.
                tab.set_hidden(!visible);
            }
            host.freeze(!visible);
            self.visible = visible;
        }
        if self.focused != Some(focused) {
            self.text_focus.reset();
            self.char_key = None;
            host.web(WebAction::Focus(focused));
            self.focused = Some(focused);
            if focused {
                self.touched = Instant::now();
            }
        }
    }
    pub fn action(&mut self, action: WebAction) {
        if self.question.is_some()
            || self.upload.is_some()
            || self.stalled().is_some()
            || (self.held.between
                && !matches!(
                    action,
                    WebAction::Click { down: false, .. }
                        | WebAction::Key { down: false, .. }
                        | WebAction::Leave
                        | WebAction::Focus(false)
                        | WebAction::CancelComposition
                ))
            || !self.text_focus.accepts(&action)
        {
            return;
        }
        if !matches!(
            action,
            WebAction::Leave | WebAction::Focus(_) | WebAction::Key { down: false, .. }
        ) {
            self.keep_current();
        }
        if !self.tools_focused()
            && matches!(
                action,
                WebAction::Click { down: true, .. }
                    | WebAction::Assist { .. }
                    | WebAction::Key { down: true, .. }
                    | WebAction::Text(_)
                    | WebAction::Compose { .. }
                    | WebAction::CommitComposition(_)
                    | WebAction::FinishComposition
                    | WebAction::Paste(_)
                    | WebAction::Back
                    | WebAction::Forward
                    | WebAction::Reload { .. }
                    | WebAction::Load(_)
                    | WebAction::OpenStopped(_)
            )
        {
            self.document.local_action();
        }
        if matches!(
            action,
            WebAction::Load(_)
                | WebAction::OpenStopped(_)
                | WebAction::Reload { .. }
                | WebAction::Back
                | WebAction::Forward
        ) {
            self.leave_fullscreen();
        }
        if matches!(
            action,
            WebAction::Click { down: true, .. }
                | WebAction::Assist { .. }
                | WebAction::Load(_)
                | WebAction::OpenStopped(_)
                | WebAction::Back
                | WebAction::Forward
                | WebAction::Reload { .. }
        ) {
            self.text_focus.reset();
        }
        match &action {
            WebAction::Key { .. }
            | WebAction::Text(_)
            | WebAction::Compose { .. }
            | WebAction::CommitComposition(_)
            | WebAction::FinishComposition
            | WebAction::Paste(_)
            | WebAction::Edit(_)
                if self.tools_focused() => {}
            WebAction::Load(_) if self.preview => self.document.private_result = true,
            WebAction::Zoom(n) => self.zoom = *n,
            WebAction::Find { next: false, .. } => self.matches = (0, 0),
            WebAction::Key { .. }
            | WebAction::Text(_)
            | WebAction::Compose { .. }
            | WebAction::CommitComposition(_)
            | WebAction::FinishComposition
            | WebAction::Paste(_)
            | WebAction::Edit(_) => self.pending_input.send(&action, Instant::now()),
            WebAction::Leave => self.hover.clear(),
            _ => {}
        }
        if let Some(host) = &self.host {
            self.sign_in.send(host.as_ref(), action);
        }
    }
    pub fn motion(&mut self, position: Point<Pixels>) {
        let local = position - self.bounds.origin;
        let x = f32::from(local.x) / f32::from(self.bounds.size.width).max(1.);
        let y = f32::from(local.y) / f32::from(self.bounds.size.height).max(1.);
        self.input(Input::Motion(
            x as f64 * self.size.width() as f64,
            y as f64 * self.size.height() as f64,
        ));
    }
    pub fn input(&mut self, input: Input) {
        if self.question.is_some()
            || self.upload.is_some()
            || self.stalled().is_some()
            || (self.held.between
                && !matches!(
                    input,
                    Input::Key(_, false) | Input::Button(_, false) | Input::Resize(_)
                ))
        {
            return;
        }
        if let Some(host) = &mut self.host {
            host.send(input);
        }
    }
    fn clear(&mut self, cx: &mut App) {
        if let Some(img) = self.image.take() {
            cx.drop_image(img, None)
        }
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        self.texture.take();
    }
    pub fn retire(&mut self, cx: &mut App) {
        self.reader = reader::Reader::default();
        self.capture = None;
        self.cancel_switch(cx);
        self.cancel_upload();
        self.cancel_dialog();
        self.drop_download();
        self.close_inspector();
        self.clear(cx);
        // A page that outlives its engine still owes the row what it showed.
        let mut owed = std::mem::take(&mut self.held).events;
        owed.retain(|e| matches!(e, WebEvent::Address { .. } | WebEvent::Title { .. }));
        self.held.events = owed;
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        self.native.take();
        if let Some(host) = self.host.take() {
            host.stop();
            cx.background_executor()
                .spawn(async move { drop(host) })
                .detach();
        }
    }

    fn poll_current(
        &mut self,
        core: &Session,
        hold: bool,
        out: &mut Vec<Signal>,
        cx: &mut App,
    ) -> bool {
        self.advance_native();
        let Some(host) = &self.host else {
            if hold || self.held.events.is_empty() {
                return false;
            }
            let owed = std::mem::take(&mut self.held).events;
            return self.apply(core, owed, None, out, cx);
        };
        self.blocking.fallback = host.rules_fallback().is_some();
        if let Some(error) = host.error() {
            self.blocking.unusable = host.rules_unusable();
            if self.download.is_some() {
                out.push(Signal::DownloadFailed(
                    "The browser engine stopped during the download.",
                ));
            }
            self.retire(cx);
            self.loading = false;
            self.failure = Some(error);
            return true;
        }
        let mut frame = host.take_surface();
        let mut events = host.events();
        let before = self.health.stalled();
        let now = Instant::now();
        events.retain(|event| {
            if let WebEvent::Pulse(id) = event {
                self.health.reply(*id, now);
                return false;
            }
            true
        });
        let mut changed = false;
        if hold {
            if self.held.collect(&mut events, self.loading).is_err() {
                self.retire(cx);
                self.loading = false;
                self.failure = Some("The page sent too many updates.".into());
                return true;
            }
            if self.held.between && frame.is_some() {
                self.held.frame = frame.take();
            }
        } else if !self.held.events.is_empty() {
            let held = std::mem::take(&mut self.held);
            changed = self.apply(core, held.events, None, out, cx);
            self.blocking.merge(held.blocking);
            if frame.is_none() {
                frame = held.frame.filter(|p| self.size.accepts(p.size()));
            }
        }
        changed |= self.apply(core, events, frame, out, cx);
        if self.blocking.overdue(now) {
            out.push(Signal::RulesReady(false));
        }
        // Consume queued frames and prompts before deciding whether the
        // engine is late. A hidden or suspended tab can be hours old.
        let painted = self.image.is_some() || self.native_painted();
        let waiting = !painted
            && self.question.is_none()
            && self.attachment.is_none()
            && self.capture.is_none()
            && self.upload.is_none()
            && self.download.is_none()
            && self.failure.is_none()
            && !self.inspector.active()
            // Compiling takes longer than a frame may. Only past this does
            // the wait count as an engine that hangs.
            && !(self.waits_for_rules() && self.started.elapsed() < PREPARE_LIMIT);
        if self.visible || !waiting {
            self.health.need_frame(now, waiting);
        }
        if self.visible
            && painted
            && let Some(host) = &self.host
        {
            // A breakpoint can pause the page intentionally. Its inspector
            // still needs to accept input while the document is stopped.
            let document = self.question.is_none()
                && !self.inspector.active()
                && self.failure.is_none()
                && self.attachment.is_none();
            if let Some(id) = self.health.check(now, document) {
                host.pulse(id, document);
            }
        }
        if self.health.stalled() != before {
            self.char_key = None;
            self.hover.clear();
            self.selection.clear();
            return true;
        }
        changed
    }
    /// The engine shows no document for the address it was asked to open.
    fn fail(&mut self, core: &Session, reason: String) {
        self.document.loaded(core, false);
        self.leave_fullscreen();
        self.context = Arc::new(());
        self.submission_document = Arc::new(());
        self.decline_capture();
        self.cancel_dialog();
        self.cancel_upload();
        self.failure = Some(reason);
        self.loading = false;
    }
    fn apply(
        &mut self,
        core: &Session,
        events: Vec<WebEvent>,
        frame: Option<mellow_host::Surface>,
        out: &mut Vec<Signal>,
        cx: &mut App,
    ) -> bool {
        let changed = frame.is_some() || !events.is_empty();
        for event in events {
            match event {
                WebEvent::Capture(event) => self.receive_capture(event),
                WebEvent::Upload(event) => self.receive_upload(event, core.is_protected()),
                WebEvent::Dialog(event) => self.receive_dialog(event, core.is_protected()),
                WebEvent::Download(event) => {
                    self.receive_download(event, core.is_protected(), out, cx)
                }
                WebEvent::Version(v) => self.version = v,
                WebEvent::Fullscreen(true) => {
                    self.fullscreen.get_or_insert_with(Instant::now);
                    if !self.visible {
                        self.leave_fullscreen();
                    }
                }
                WebEvent::Fullscreen(false) => self.fullscreen = None,
                WebEvent::Pulse(_) | WebEvent::RendererProcess(_) => {}
                WebEvent::Inspector(id, event) => {
                    if self.inspector.receive(id, event) {
                        out.push(Signal::InspectorFailed);
                    }
                }
                WebEvent::Address {
                    url,
                    share,
                    same_document,
                } => {
                    self.context = Arc::new(());
                    self.window_grip = None;
                    let was_unsaved = self.document.address_unsaved();
                    if self.document.url != url || !share {
                        self.keep_current();
                    }
                    self.decline_capture();
                    self.cancel_dialog();
                    self.cancel_upload();
                    if same_document {
                        self.document.history_changed(core, url, share);
                        if !self.loading {
                            self.document.loaded(core, self.failure.is_none());
                        }
                    } else {
                        self.submission_document = Arc::new(());
                        self.read_page(false);
                        self.leave_fullscreen();
                        self.pending_input = PendingInput::default();
                        self.text_focus.reset();
                        self.blocking.begin();
                        self.document.committed(core, url, share);
                    }
                    if !was_unsaved && self.document.address_unsaved() {
                        out.push(Signal::AddressNotSaved);
                    }
                    self.attachment = None;
                    self.hover.clear();
                    self.selection.clear();
                }
                WebEvent::Title { url, title } => self.document.title_changed(core, &url, title),
                WebEvent::Loading {
                    running,
                    back,
                    forward,
                } => {
                    self.back = back;
                    self.forward = forward;
                    if running && !self.loading {
                        self.window_grip = None;
                        self.context = Arc::new(());
                        self.failure = None;
                        self.blocking.stopped = None;
                        self.blocking.unusable = false;
                    }
                    self.loading = running;
                    if !running {
                        self.document.loaded(core, self.failure.is_none());
                    }
                }
                WebEvent::Failure { code, .. } => {
                    self.fail(core, describe_failure(self.engine, code));
                    self.blocking.unusable = code == mellow_surface::RULES_UNUSABLE;
                }
                // The tab keeps its address until the owner opens this one.
                WebEvent::Stopped { url } => {
                    self.fail(core, "Mellow Next stopped this page.".into());
                    self.blocking.stopped = Some(url);
                }
                WebEvent::Filtering {
                    enabled,
                    blocked,
                    recent,
                } => self.blocking.report(enabled, blocked, recent),
                WebEvent::RulesApplied(n) if self.blocking.confirm(n) => {
                    out.push(Signal::RulesReady(true))
                }
                WebEvent::Open { url, .. } if self.visible && self.preview => {
                    // A user-initiated new window stays in the same disposable profile.
                    if let Some(dest) = mellow_address::page(&url) {
                        self.action(WebAction::Load(dest.url));
                    }
                }
                WebEvent::Open { url, background } if self.visible && !self.document.detached() => {
                    out.push(Signal::Open(self.link(&url), background))
                }
                WebEvent::WindowGrip { x, y } => self.window_grip = Some((x, y)),
                WebEvent::Cursor(p) => self.cursor = cursor(p),
                WebEvent::Hover(url) => self.hover = url,
                WebEvent::Icon {
                    url,
                    width,
                    height,
                    bgra,
                } if url == self.document.url && !self.document.private_result => {
                    self.document
                        .remember_icon(core, &url, width, height, bgra.clone());
                    if let Some(revision) = self.document.navigation_id()
                        && let Some(icon) = image(width, height, bgra)
                    {
                        out.push(Signal::Icon(revision.to_owned(), icon));
                    }
                }
                WebEvent::Matches { index, total } => self.matches = (index, total),
                WebEvent::Context {
                    link,
                    x,
                    y,
                    editable,
                    selection,
                } if self.visible => out.push(Signal::Context {
                    link: self.link(&link),
                    x,
                    y,
                    editable,
                    selection,
                }),
                WebEvent::Selection(text) => self.selection = text,
                WebEvent::Accessibility(doc) => self.reader.receive(doc),
                WebEvent::CompositionBounds { x, y, height } if self.text_focus().is_some() => {
                    self.text_focus.place(x, y, height)
                }
                WebEvent::Edited => {
                    self.pending_input = PendingInput::default();
                    self.keep_current();
                    self.document.dirty = true;
                }
                WebEvent::Sound {
                    requested,
                    hidden,
                    muted,
                } if !hidden && self.visible && requested == self.muted && requested != muted => {
                    out.push(Signal::SoundFailed)
                }
                WebEvent::Refused if self.visible => out.push(Signal::Refused),
                WebEvent::SignInField(field) => self.sign_in.field_changed(field),
                WebEvent::InputInterrupted => {
                    self.sign_in.interrupt();
                    if self.visible {
                        out.push(Signal::InputInterrupted);
                    }
                }
                _ => {}
            }
        }
        if let Some(frame) = frame {
            self.clear(cx);
            self.image = match frame {
                mellow_host::Surface::Pixels(f) => image(f.size.width(), f.size.height(), f.pixels),
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                mellow_host::Surface::Texture(source) => {
                    // A tiny placeholder supplies GPUI's cache identity. The
                    // atlas imports the full texture on demand during paint.
                    let handle = image(1, 1, vec![0; 4]).expect("one BGRA pixel");
                    self.texture = Some(crate::graphics::register(handle.id, source));
                    Some(handle)
                }
            };
        }
        changed
    }
}
fn viewport(b: Bounds<Pixels>) -> Size {
    Size::new(
        f32::from(b.size.width.max(px(1.))).round() as u32,
        f32::from(b.size.height.max(px(1.))).round() as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_login_target_can_never_move_to_another_document() {
        let page = std::sync::Arc::new(());
        let target = super::LoginTarget::new(&page, "https://login.example".into());
        assert!(target.matches(&page, "https://login.example"));
        assert!(!target.matches(&page, "https://login.example:444"));
        assert!(!target.matches(&std::sync::Arc::new(()), "https://login.example"));
        assert_eq!(format!("{target:?}"), "LoginTarget");
        drop(page);
        assert!(target.document.upgrade().is_none());
        assert!(!target.matches(&std::sync::Arc::new(()), "https://login.example"));
    }

    #[test]
    fn scrolling_or_typing_a_shortcut_never_latches_an_edit() {
        let start = Instant::now();
        for (code, text) in [(32, " "), (70, "f"), (8, ""), (46, "")] {
            let mut pending = PendingInput::default();
            let action = |down| WebAction::Key {
                code,
                text: text.into(),
                down,
                modifiers: 0,
            };
            pending.send(&action(true), start);
            assert!(pending.active(start + Duration::from_millis(15)));
            pending.send(&action(false), start + Duration::from_millis(190));
            assert!(!pending.active(start + Duration::from_millis(260)));
        }
        let mut pending = PendingInput::default();
        for action in [
            WebAction::Edit(mellow_host::Edit::Copy),
            WebAction::Focus(true),
            WebAction::Key {
                code: 13,
                text: "\r".into(),
                down: true,
                modifiers: 0,
            },
        ] {
            pending.send(&action, start);
            assert!(!pending.active(start));
        }
    }

    #[test]
    fn comparisons_only_offer_distinct_installed_engines() {
        for mask in 0..(Adapters::LADYBIRD << 1) {
            if mask & Adapters::GUIDE != 0 && mask & Adapters::LADYBIRD != 0 {
                continue; // The offline guide replaces the normal adapter.
            }
            let installed = Adapters(mask);
            let options = installed.comparisons();
            let count = installed.available().count();
            let all = (1 << count) - count - 1;
            assert_eq!(options.len(), all);
            if (2..=4).contains(&count) {
                assert_eq!(options[0], installed);
            }
            for (index, option) in options.iter().enumerate() {
                assert!(!options[..index].contains(option));
                assert!((2..=4).contains(&option.available().count()));
                if index > 0 {
                    assert!(options[index - 1].available().count() >= option.available().count());
                }
                assert!(option.available().all(|e| installed.supports(e)));
            }
        }
    }

    #[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
    #[test]
    fn only_the_offline_drivers_can_route_their_pages_to_ladybird() {
        let eligible = |url| ladybird_site(url, std::num::NonZeroU16::new(7890).unwrap());
        if cfg!(feature = "ladybird-audio-test") {
            assert!(eligible("http://127.0.0.1:7890/tone-a"));
            assert!(!eligible("http://127.0.0.1:7891/tone-a"));
            assert!(!eligible("http://127.0.0.1:7890/tone-a?other"));
            assert!(!eligible("http://127.0.0.1:7890/lookout"));
            return;
        }
        assert!(!eligible("http://127.0.0.1:7890/tone-a"));
        assert!(eligible("https://127.0.0.1:7890/field-check"));
        assert!(!eligible("http://127.0.0.1:7890/field-check"));
        assert!(!eligible("https://127.0.0.1:7890/lookout"));
        assert!(eligible("http://127.0.0.1:7890/lookout"));
        assert!(eligible("http://127.0.0.1:7890/preedit"));
        assert!(eligible("http://127.0.0.1:7890/reader"));
        assert!(!eligible("http://127.0.0.1:7890/reader?other"));
        assert!(!eligible("http://127.0.0.1:7890/long-reader"));
        assert!(eligible("https://127.0.0.1:7890/field-check?save"));
        assert!(!eligible("https://127.0.0.1:7891/field-check"));
        assert!(!eligible("https://127.0.0.1:7890@host.invalid/field-check"));
        assert!(!eligible("http://127.0.0.1:7890/write-filter"));
        assert!(!eligible("https://127.0.0.1:7890/field-check?save#x"));
    }

    #[cfg(any(
        all(target_os = "linux", feature = "ladybird-site"),
        feature = "ladybird-guide"
    ))]
    #[test]
    fn fixture_groups_require_named_peers_and_resolve_the_first_leader() {
        let all = Adapters(15);
        assert_eq!(
            all.fixture_group("Ladybird,Gecko", "Ladybird"),
            Some((Adapters(10), 1))
        );
        assert_eq!(
            all.fixture_group("WebKit,Chromium,Ladybird", "Ladybird"),
            Some((Adapters(13), 1))
        );
        for group in [
            "",
            "Ladybird",
            "Gecko,WebKit",
            "Chromium,Ladybird,Ladybird",
            "Unknown,Ladybird",
        ] {
            assert_eq!(all.fixture_group(group, "Ladybird"), None, "{group}");
        }
        assert_eq!(
            Adapters(10).fixture_group("Chromium,Ladybird", "Ladybird"),
            None
        );
    }

    #[cfg(feature = "mac-webkit")]
    #[test]
    fn webkit_checks_require_the_native_pane_with_at_least_one_other_peer() {
        let local = Adapters(7);
        let group = |names| local.fixture_group(names, "WebKit");
        assert_eq!(group("Chromium,WebKit"), Some((Adapters(5), 0)));
        assert_eq!(group("WebKit,Gecko"), Some((Adapters(6), 1)));
        assert_eq!(group("WebKit,Chromium,Gecko"), Some((local, 2)));
        for invalid in [
            "WebKit",
            "Chromium,Gecko",
            "Ladybird,WebKit",
            "WebKit,WebKit",
        ] {
            assert_eq!(group(invalid), None);
        }
    }

    #[test]
    fn optional_tab_engines_never_replace_defaults_or_run_in_protected_spaces() {
        let stock = Adapters(3);
        let local = Adapters(3 | Adapters::LADYBIRD);
        let name = "Ladybird";
        assert_eq!(local.for_tabs(false).resolve(name), name);
        assert_eq!(local.for_tabs(true).resolve(name), "Chromium");
        assert_eq!(local.resolve_live(name, "Gecko"), name);
        assert_eq!(stock.resolve_live(name, "Gecko"), "Gecko");
        assert_eq!(stock.resolve(name), "Chromium");
        assert_eq!(
            local.available().collect::<Vec<_>>(),
            ["Chromium", "Gecko", "Ladybird"]
        );
        assert_eq!(local.resolve("Inherit"), "Chromium");
        assert_eq!(Adapters(Adapters::LADYBIRD).resolve("Inherit"), "Chromium");
        assert_eq!(local.comparisons().len(), 4);
        assert!(local.comparisons().iter().all(|group| !group.guide()));
        assert_eq!(
            local.for_comparison("http://127.0.0.1:8080/case/guide", true),
            stock
        );
        #[cfg(feature = "ladybird-guide")]
        {
            assert!(local.for_guide().supports("Ladybird"));
            assert_eq!(
                Adapters(0).for_guide().supports("WebKit"),
                cfg!(target_os = "macos")
            );
        }
        assert_eq!(
            local.for_comparison("https://example.test/case/compare", true),
            stock
        );
    }

    #[test]
    fn native_webkit_is_a_local_choice_for_eligible_ordinary_comparisons_only() {
        let local = Adapters(3);
        for address in ["https://example.test/", "http://127.0.0.1:8000/dev"] {
            assert_eq!(local.for_comparison(address, true), local);
            let comparison = local.for_comparison(address, false);
            assert_eq!(
                comparison.supports("WebKit"),
                cfg!(all(target_os = "macos", feature = "mac-webkit"))
            );
            assert!(!comparison.supports("Ladybird"));
        }
        assert_eq!(local.for_comparison("http://example.test/", false), local);
        assert_eq!(local.resolve("WebKit"), "Chromium");
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        {
            assert_eq!(
                Adapters(7).for_comparison("https://example.test/", true),
                local
            );
            assert_eq!(
                Adapters(7).for_comparison("http://example.test/", false),
                local
            );
            assert_eq!(
                Adapters(7).for_comparison("https://example.test/", false),
                Adapters(7)
            );
        }
    }

    #[test]
    fn prefer_the_requested_engine_before_falling_back_locally() {
        let both = Adapters(3);
        let triple = Adapters(7);
        assert_eq!(
            triple.comparisons(),
            [triple, both, Adapters(5), Adapters(6)]
        );
        assert_eq!(triple.resolve("WebKit"), "WebKit");
        assert_eq!(triple.resolve("Inherit"), "Chromium");
        assert_eq!(
            triple.available().collect::<Vec<_>>(),
            ["Chromium", "Gecko", "WebKit"]
        );
        let single = Adapters(4);
        assert_eq!(single.resolve("Gecko"), "WebKit");
        assert_eq!(single.resolve("Inherit"), "WebKit");
        assert_eq!(both.resolve("Gecko"), "Gecko");
        assert_eq!(both.resolve("Chromium"), "Chromium");
        assert_eq!(both.resolve("Inherit"), "Chromium");
        assert_eq!(both.resolve("WebKit"), "Chromium");
        assert!(!both.supports("WebKit"));
        assert_eq!(Adapters(2).resolve("WebKit"), "Gecko");
        assert_eq!(Adapters(1).resolve("Gecko"), "Chromium");
    }

    #[test]
    fn an_engine_for_other_devices_never_moves_a_live_page() {
        let windows = Adapters(3);
        assert_eq!(windows.resolve_live("WebKit", "Gecko"), "Gecko");
        assert_eq!(windows.resolve_live("WebKit", "Chromium"), "Chromium");
        // A new page for the same preference still takes the fallback.
        assert_eq!(windows.resolve("WebKit"), "Chromium");
        // An installed engine and the platform default move it as before.
        assert_eq!(windows.resolve_live("Chromium", "Gecko"), "Chromium");
        assert_eq!(windows.resolve_live("Gecko", "Chromium"), "Gecko");
        assert_eq!(windows.resolve_live("Inherit", "Gecko"), "Chromium");
        assert_eq!(Adapters(7).resolve_live("WebKit", "Gecko"), "WebKit");
        assert_eq!(Adapters(2).resolve_live("Chromium", "Gecko"), "Gecko");
    }
}
