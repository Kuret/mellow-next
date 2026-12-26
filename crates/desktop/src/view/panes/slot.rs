use gpui::{App, Bounds, Pixels, RenderImage};
use image::{Frame, RgbaImage};
use mellow_host::{Host, Input, Mode, Size};
use mellow_model::{Adapter, Blocking, Engine, Requirements, resolve};
use mellow_session::{Row, Session};
use std::{
    cell::Cell,
    env,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) fn name(engine: Engine) -> &'static str {
    match engine {
        Engine::Chromium => "Chromium",
        Engine::Gecko => "Gecko",
        Engine::WebKit => "WebKit",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Choice {
    pub engine: Engine,
    pub isolated: bool,
    pub ubo: bool,
    pub filtering: bool,
}

fn cef_helper() -> Option<PathBuf> {
    if let Some(configured) = env::var_os("MELLOW_CEF_OSR") {
        return Some(configured.into());
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    if let Some(dir) = env::current_exe()
        .ok()
        .as_deref()
        .and_then(|path| path.parent())
    {
        #[cfg(target_os = "windows")]
        let helper = dir.join("cef").join("mellowcef.exe");
        #[cfg(target_os = "macos")]
        let helper = dir
            .parent()?
            .join("Helpers/mellowcef.app/Contents/MacOS/mellowcef");
        if helper.is_file() {
            return Some(helper);
        }
    }
    None
}

impl Choice {
    pub fn new(engine: Engine, isolated: bool) -> Self {
        Self {
            engine,
            isolated,
            filtering: engine == Engine::Chromium && cef_helper().is_some(),
            ubo: engine == Engine::Gecko
                && !isolated
                && env::var_os("MELLOW_FIREFOX_UBO").is_some(),
        }
    }
    pub fn offscreen(self) -> bool {
        self.engine == Engine::Chromium && cef_helper().is_some()
    }

    pub fn binary(self) -> Option<PathBuf> {
        if !cfg!(target_os = "linux") && !self.offscreen() {
            return None;
        }
        let path = match (self.engine, self.ubo) {
            (Engine::Chromium, false) if self.offscreen() => {
                return cef_helper().filter(|p| p.is_file());
            }
            (Engine::Chromium, false) => "MELLOW_CEF",
            (Engine::Gecko, true) if !self.isolated => "MELLOW_FIREFOX_UBO",
            (Engine::Gecko, false) => "MELLOW_FIREFOX",
            _ => return None,
        };
        env::var_os(path).map(PathBuf::from).filter(|p| p.is_file())
    }
    pub fn for_tab(row: &Row) -> Option<Self> {
        let requested = match row.requested.as_str() {
            "Gecko" => Some(Engine::Gecko),
            "WebKit" => Some(Engine::WebKit),
            "Chromium" => Some(Engine::Chromium),
            _ => None,
        };
        let available: Vec<_> = [Engine::Chromium, Engine::Gecko]
            .into_iter()
            .map(|e| Self::new(e, false))
            .filter(|c| c.binary().is_some())
            .map(|c| Adapter {
                engine: c.engine,
                isolated: true,
                blocker: if c.ubo {
                    Blocking::FullUbo
                } else if c.filtering {
                    Blocking::BuiltIn
                } else {
                    Blocking::None
                },
                isolated_extensions: false,
            })
            .collect();
        resolve(requested, &available, Requirements::default()).map(|a| Self::new(a.engine, false))
    }
    pub fn other(self) -> Self {
        Self::new(
            if self.engine == Engine::Gecko {
                Engine::Chromium
            } else {
                Engine::Gecko
            },
            self.isolated,
        )
    }
}

struct Live {
    choice: Choice,
    host: Box<dyn Host>,
    id: String,
    started: Instant,
    hidden_since: Option<Instant>,
    persist: bool,
}

impl Live {
    fn new(session: &Session, choice: Choice, size: Size, persist: bool) -> anyhow::Result<Self> {
        let binary = choice.binary().ok_or_else(|| {
            anyhow::anyhow!(
                "{} is unavailable. Check the helper path for this platform.",
                name(choice.engine)
            )
        })?;
        let page = if choice.ubo {
            session.ubo_check()?
        } else {
            session.page(choice.isolated)?
        };
        let mode = if choice.offscreen() {
            Mode::Offscreen {
                filtering: choice.filtering,
            }
        } else {
            Mode::Wayland(choice.engine)
        };
        let host = mellow_host::launch(mode, binary, page.url, size)?;
        Ok(Self {
            choice,
            host,
            id: page.id,
            started: Instant::now(),
            hidden_since: None,
            persist,
        })
    }
    fn retire(self, cx: &mut App) {
        self.host.stop();
        cx.background_executor()
            .spawn(async move { drop(self) })
            .detach();
    }
}

pub(super) struct Slot {
    pub tab: Option<String>,
    pub title: String,
    navigation: String,
    pub recovery: bool,
    pub reopening: bool,
    pub choice: Choice,
    pub bounds: Rc<Cell<Bounds<Pixels>>>,
    pub image: Option<Arc<RenderImage>>,
    pub message: String,
    pub version: u32,
    pub confirm: Option<Choice>,
    pub typed: bool,
    pub pressed: bool,
    pub shifted: bool,
    size: Size,
    active: Option<Live>,
    loading: Option<Live>,
}

impl Slot {
    pub fn new(row: Option<&Row>, choice: Choice) -> Self {
        Self {
            tab: row.map(|r| r.id.clone()),
            title: row.map(|r| r.title.clone()).unwrap_or_default(),
            navigation: row.map(|r| r.navigation_id.clone()).unwrap_or_default(),
            recovery: false,
            reopening: false,
            choice,
            bounds: Rc::new(Cell::default()),
            image: None,
            message: String::new(),
            version: 0,
            confirm: None,
            typed: false,
            pressed: false,
            shifted: false,
            size: Size::new(440, 640),
            active: None,
            loading: None,
        }
    }

    pub fn generation(&self) -> Option<&str> {
        self.active.as_ref().map(|live| live.id.as_str())
    }

    pub fn bind(&mut self, row: &Row) {
        self.tab = Some(row.id.clone());
        self.navigation = row.navigation_id.clone();
        self.title = row.title.clone();
        self.message.clear();
        self.recovery = false;
        self.reopening = false;
    }

    pub fn reconcile(&mut self, rows: &[Row], core: &Session, cx: &mut App) -> bool {
        let Some(id) = &self.tab else {
            return true;
        };
        if let Some(row) = rows.iter().find(|row| row.id == *id)
            && row.navigation_id == self.navigation
        {
            self.title.clone_from(&row.title);
            return true;
        }
        // Never send form contents or let a superseded engine update the old
        // tab. Preserve the current live surface until the user deals with it.
        if self.active.as_ref().is_some_and(|live| {
            self.typed
                || core
                    .evidence(live.id.clone())
                    .is_some_and(|e| e.keystrokes > 0)
        }) {
            if let Some(old) = self.loading.take() {
                old.retire(cx);
            }
            self.tab = None;
            self.recovery = true;
            self.confirm = None;
            self.message =
                "This tab closed or changed page. Your text is still here on this device.".into();
            return true;
        }
        self.stop(cx);
        false
    }

    pub fn start(&mut self, core: &Session, choice: Choice, persist: bool, cx: &mut App) {
        if self.typed && self.confirm != Some(choice) {
            self.confirm = Some(choice);
            self.message =
                "This will discard your test input. Click the same button again to continue."
                    .into();
            return;
        }
        self.confirm = None;
        self.message.clear();
        if let Some(old) = self.loading.take() {
            old.retire(cx)
        }
        match Live::new(core, choice, self.size, persist) {
            Ok(live) => self.loading = Some(live),
            Err(error) => self.message = error.to_string(),
        }
    }

    pub fn input(&mut self, event: Input) {
        if let Some(live) = self.active.as_mut()
            && !live.host.frozen()
        {
            // Cover the short gap before the page reports its first input.
            if let Input::Key(2..=13 | 16..=27 | 30..=41 | 44..=53 | 57, true) = event {
                self.typed = true;
            }
            live.host.send(event);
        }
    }
    pub fn available(&self) -> bool {
        self.active.is_some()
    }
    pub fn starting(&self) -> bool {
        self.loading.is_some()
    }
    pub fn frozen(&self) -> bool {
        self.active.as_ref().is_some_and(|live| live.host.frozen())
    }
    pub fn set_hidden(&mut self, hidden: bool) {
        for live in self.active.iter_mut().chain(self.loading.iter_mut()) {
            if hidden && !live.host.frozen() {
                live.host.freeze(true);
                live.hidden_since = Some(Instant::now());
            } else if !hidden && let Some(since) = live.hidden_since.take() {
                // A manual freeze must survive a round trip to the sidebar.
                live.started += since.elapsed();
                live.host.freeze(false);
            }
        }
    }

    pub fn toggle_freeze(&self) {
        if let Some(live) = &self.active {
            live.host.freeze(!live.host.frozen())
        }
    }

    fn clear_image(&mut self, cx: &mut App) {
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None)
        }
    }
    pub fn stop(&mut self, cx: &mut App) {
        self.clear_image(cx);
        for live in [self.active.take(), self.loading.take()]
            .into_iter()
            .flatten()
        {
            live.retire(cx)
        }
        self.confirm = None;
        self.typed = false;
        self.pressed = false;
        self.shifted = false;
        self.version = 0;
        self.message.clear();
    }

    fn present(&mut self, frame: mellow_host::Frame, cx: &mut App) {
        let Some(pixels) =
            RgbaImage::from_raw(frame.size.width(), frame.size.height(), frame.pixels)
        else {
            return;
        };
        // GPUI accepts BGRA bytes in an image::Frame.
        let image = Arc::new(RenderImage::new([Frame::new(pixels)]));
        self.clear_image(cx);
        self.image = Some(image);
    }

    /// Retain the old host until the replacement has rendered and run its
    /// control script. A failed launch cannot take an existing pane down.
    pub fn poll(&mut self, core: &Session, cx: &mut App) -> (bool, Option<Engine>) {
        let bounds = self.bounds.get().size;
        let size = Size::new(
            f32::from(bounds.width).round() as u32,
            f32::from(bounds.height).round() as u32,
        );
        let mut changed = false;
        let mut save = None;
        if bounds.width > gpui::px(0.) && bounds.height > gpui::px(0.) && self.size != size {
            self.size = size;
            self.clear_image(cx);
            for live in self.active.iter_mut().chain(self.loading.iter_mut()) {
                live.host.send(Input::Resize(size));
            }
            changed = true;
        }
        if let Some(live) = &self.active {
            if let Some(msg) = live.host.error() {
                self.active.take().unwrap().retire(cx);
                self.clear_image(cx);
                self.message = msg;
                changed = true;
            } else if let Some(frame) = live.host.take_frame() {
                if let Some(e) = core.evidence(live.id.clone()) {
                    self.typed |= e.keystrokes > 0;
                }
                self.present(frame, cx);
                changed = true;
            }
        }
        if let Some(next) = &self.loading {
            let failed = next.host.error().or_else(|| {
                (next.started.elapsed() > Duration::from_secs(22))
                    .then(|| "The engine did not finish loading. Try restarting it.".into())
            });
            if let Some(message) = failed {
                self.loading.take().unwrap().retire(cx);
                self.message = message;
                changed = true;
            } else if let Some(evidence) = core.evidence(next.id.clone())
                && evidence.ready > 0
                && evidence.controls > 0
                && let Some(frame) = next.host.take_frame()
            {
                let ready = self.loading.take().unwrap();
                if let Some(old) = self.active.replace(ready) {
                    old.retire(cx)
                }
                let live = self.active.as_ref().unwrap();
                self.choice = live.choice;
                if live.persist {
                    save = Some(live.choice.engine)
                }
                self.version = evidence.engine_major;
                self.typed = false;
                self.pressed = false;
                self.shifted = false;
                self.present(frame, cx);
                changed = true;
            }
        }
        (changed, save)
    }
}
