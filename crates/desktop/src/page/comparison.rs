//! A linked comparison owns disposable browser processes. It cannot reach
//! the session, the normal profile, shared layout, clipboard or sync.
#[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
mod guide;
#[cfg(all(target_os = "macos", feature = "native-webkit"))]
mod macos;
#[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
pub use guide::GuideCheck;
#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub use macos::check_webkit_sites;
#[cfg(all(target_os = "linux", feature = "ladybird-site"))]
mod steps;
#[cfg(all(target_os = "linux", feature = "ladybird-site"))]
pub use steps::SiteSteps;
mod difference;
pub use difference::Inspection;
mod measurement;
mod size;
use measurement::Measurement;
pub use size::PageSize;

use super::{Adapters, TextFocus, cursor, health::Health, image, viewport};
use crate::layout::{GAP, Pos, Rect, rect};
use gpui::{App, CursorStyle, RenderImage};
use mellow_host::{
    ComparisonPort, Host, Input, Size, WebAction as Web, WebEvent as Event,
    compare::{Action, Command, Gesture, Instruction, Key, Point, Reason, Replay, Stopped},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(all(target_os = "macos", feature = "mac-webkit"))]
pub(super) fn allows_webkit(address: &str) -> bool {
    super::webkit::allowed(address)
}

/// A pending decision is valid for one pane at one history entry only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryStep {
    pane: usize,
    entry: u64,
    pub forward: bool,
    pub edited: bool,
}

/// The confirmation covers the pages the user saw when they opened it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReturnStep {
    comparison: Instant,
    entries: [u64; 4],
}

pub struct Pane {
    pub engine: &'static str,
    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
    guide: Option<guide::Report>,
    pub version: String,
    pub bounds: Rect,
    pub caption: Option<Rect>,
    pub cursor: CursorStyle,
    pub image: Option<Arc<RenderImage>>,
    pub url: String,
    pub loading: bool,
    pub failed: bool,
    host: Option<Box<dyn Host>>,
    #[cfg(all(target_os = "macos", feature = "native-webkit"))]
    native: Option<macos::NativePane>,
    size: Size,
    measurement: Measurement,
    text_focus: TextFocus,
    port: ComparisonPort,
    health: Health,
    awaiting_frame: bool,
    shared: bool,
    entry: u64,
    back: bool,
    forward: bool,
    edited: bool,
}

fn split(bounds: Rect, index: usize, count: usize) -> Rect {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let columns = if count == 4 && width < 4. * 310. && height >= 246. {
        // Four phone-width panes otherwise shrink below the renderer's
        // minimum width on small displays. Keep peers in reading order.
        2
    } else if width < 310. * count as f32
        && (height > width || width < 160. * count as f32 + GAP * (count - 1) as f32)
        && height >= 120. * count as f32 + GAP * (count - 1) as f32
    {
        1
    } else {
        count
    };
    grid_cell(bounds, index, count, columns)
}

fn grid_cell(bounds: Rect, index: usize, count: usize, columns: usize) -> Rect {
    let (x, y) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let share = |extent: f32, lanes: usize| {
        ((extent - GAP * (lanes - 1) as f32) / lanes as f32)
            .floor()
            .max(1.)
    };
    let w = share(width, columns);
    let h = share(height, count / columns);
    rect(
        x + (index % columns) as f32 * (w + GAP),
        y + (index / columns) as f32 * (h + GAP),
        w,
        h,
    )
}

// The labels are shell controls. Keep every caption pixel outside the
// surface used for hit testing, input replay and IME positioning.
fn label(cell: Rect) -> (Rect, Option<Rect>) {
    let extra = f32::from(cell.size.height) - 120.;
    if extra < 18. {
        return (cell, None);
    }
    let h = extra.min(26.);
    let (x, y) = (cell.left().into(), cell.top().into());
    let width = cell.size.width.into();
    let page = rect(x, y, width, f32::from(cell.size.height) - h);
    (page, Some(rect(x, page.bottom().into(), width, h)))
}

fn next_zoom(value: u16, delta: i16) -> u16 {
    // Preserve the usual ten-point steps and stop at quarter scales too.
    const STOPS: &[u16] = &[
        50, 60, 70, 75, 80, 90, 100, 110, 120, 125, 130, 140, 150, 160, 170, 175, 180, 190, 200,
    ];
    match delta.signum() {
        1 => STOPS.iter().copied().find(|&n| n > value).unwrap_or(200),
        -1 => STOPS
            .iter()
            .copied()
            .rev()
            .find(|&n| n < value)
            .unwrap_or(50),
        _ => 100,
    }
}

impl Pane {
    pub fn css_viewport(&self) -> Option<(u16, u16)> {
        let size = self.measurement.size?;
        self.ready()
            .then_some((size.width.get(), size.height.get()))
    }

    fn new(
        engine: &'static str,
        url: &str,
        cell: Rect,
        scale: f32,
        _embedded: bool,
        page_size: PageSize,
    ) -> Self {
        let (bounds, caption, size) = page_size.layout(cell, scale);
        let host = match engine {
            "Gecko" => mellow_host::gecko_helper()
                .and_then(|path| mellow_host::browse_gecko(path, url.into(), size).ok()),
            "Chromium" => mellow_host::compare_chromium(url.into(), size).ok(),
            #[cfg(all(feature = "windows-ubo", any(windows, target_os = "linux")))]
            "Chromium + uBO" => mellow_host::compare_chromium_ubo(url.into(), size).ok(),
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            "Ladybird" if !_embedded => mellow_host::ladybird_browser_helper()
                .and_then(|path| mellow_host::browse_ladybird(&path, url, size).ok()),
            #[cfg(feature = "ladybird-guide")]
            "Ladybird" if url.ends_with("/case/guide") => {
                mellow_host::guide::compare(url.into(), size).ok()
            }
            #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
            "Ladybird" => mellow_host::compare_ladybird(url.into(), size).ok(),
            #[cfg(target_os = "linux")]
            "WebKit" => mellow_host::webkit_helper()
                .and_then(|path| mellow_host::browse_webkit(path, url.into(), size).ok()),
            _ => None,
        };
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        let native = (engine == "WebKit")
            .then(|| macos::NativePane::new(url, _embedded))
            .flatten();
        let failed = host.is_none();
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        let failed = failed && native.is_none();
        if let Some(renderer) = host.as_ref() {
            renderer.web(Web::Focus(true));
            renderer.web(Web::Mute(true));
        }
        Self {
            engine,
            version: String::new(),
            #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
            guide: None,
            bounds,
            caption,
            cursor: CursorStyle::Arrow,
            image: None,
            url: String::new(),
            loading: true,
            failed,
            host,
            #[cfg(all(target_os = "macos", feature = "native-webkit"))]
            native,
            size,
            measurement: Measurement::new(Instant::now()),
            text_focus: TextFocus::default(),
            port: ComparisonPort::default(),
            health: Health::default(),
            awaiting_frame: true,
            shared: false,
            entry: 0,
            back: false,
            forward: false,
            edited: false,
        }
    }
    #[cfg(all(target_os = "macos", feature = "native-webkit"))]
    pub fn native_view(&self, w: &mut gpui::Window, cx: &mut App) -> Option<gpui::NativeView> {
        self.native.as_ref()?.mount(w, cx)
    }
    fn web(&self, action: Web) {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &self.native {
            view.web(&action);
        }
        if let Some(host) = self.host.as_ref()
            && self.text_focus.accepts(&action)
        {
            host.web(action);
        }
    }
    fn send(&mut self, command: Command) {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &self.native {
            view.send(command);
        }
        if let Some(host) = self.host.as_mut() {
            self.port.send(host.as_mut(), self.size, command);
        }
    }
    fn point(&self, pos: Pos) -> Option<Point> {
        if !self.bounds.contains(&pos) {
            return None;
        }
        let local = pos - self.bounds.origin;
        Point::from_ratio(
            f32::from(local.x) as f64 / f32::from(self.bounds.size.width) as f64,
            f32::from(local.y) as f64 / f32::from(self.bounds.size.height) as f64,
        )
    }
    fn clear(&mut self, cx: &mut App) {
        if let Some(img) = self.image.take() {
            cx.drop_image(img, None);
        }
    }

    fn close(&mut self, cx: &mut App) {
        self.clear(cx);
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        self.native.take();
        if let Some(host) = self.host.take() {
            host.stop();
            cx.background_executor()
                .spawn(async move { drop(host) })
                .detach();
        }
    }

    fn resize(&mut self, size: Size) {
        if self.size != size {
            // Display the previous image during resize, but never let a
            // click on it authorize a hit against the new layout.
            self.awaiting_frame = true;
            self.measurement = Measurement::new(Instant::now());
            self.size = size;
            #[cfg(all(target_os = "macos", feature = "native-webkit"))]
            if let Some(view) = &mut self.native {
                view.invalidate();
            }
            if let Some(host) = self.host.as_mut() {
                host.send(Input::Resize(size));
            }
        }
    }

    fn zoom(&mut self, percent: u16) {
        self.port.reset();
        self.measurement = Measurement::new(Instant::now());
        // A pending old frame can have exactly the new frame's dimensions.
        // Leave the displayed surface in place, but do not target it.
        if let Some(host) = &self.host {
            drop(host.take_surface());
        }
        self.awaiting_frame = true;
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &mut self.native {
            view.invalidate();
        }
        self.web(Web::Zoom(percent));
    }

    pub fn has_content(&self) -> bool {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if self.native.is_some() {
            return !self.awaiting_frame;
        }
        self.image.is_some()
    }

    fn presented(&self) -> bool {
        !self.failed && self.has_content() && !self.awaiting_frame && !self.stalled()
    }

    pub fn ready(&self) -> bool {
        self.presented() && self.shared && !self.loading
    }
    pub fn stalled(&self) -> bool {
        self.health.stalled().is_some()
    }

    fn interrupts_link(&self, was_ready: bool) -> bool {
        // A slow first frame already blocks all input through can_link().
        // Once the panes have been usable, never resume an interrupted gesture.
        self.failed || (was_ready && self.stalled())
    }

    fn poll(&mut self, events: &mut Vec<(usize, Event)>, lane: usize, cx: &mut App) -> bool {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &mut self.native {
            let before = self.awaiting_frame;
            let stalled = self.health.stalled().is_some();
            let now = Instant::now();
            let start = events.len();
            self.awaiting_frame = !view.poll(lane, events, self.bounds.size);
            events[start..].iter().for_each(|(_, event)| {
                if let Event::Pulse(id) = event {
                    self.health.reply(*id, now);
                }
            });
            #[cfg(feature = "mac-webkit")]
            if view.preparing_filters() {
                self.health.pause();
                return false;
            }
            self.health.need_frame(now, self.awaiting_frame);
            if !self.awaiting_frame
                && let Some(pulse) = self.health.check(now, true)
            {
                view.pulse(pulse);
            }
            return self.awaiting_frame != before || stalled != self.stalled();
        }
        let Some(host) = self.host.as_ref() else {
            return false;
        };
        if host.error().is_some() {
            self.close(cx);
            self.failed = true;
            return true;
        }
        let next = host.take_frame();
        let stalled = self.stalled();
        let now = Instant::now();
        for event in host.events() {
            if let Event::Pulse(id) = event {
                self.health.reply(id, now);
            } else {
                events.push((lane, event));
            }
        }
        if let Some(pulse) = self.health.check(now, !self.loading) {
            host.pulse(pulse, !self.loading);
        }
        let changed = next.is_some();
        if let Some(frame) = next {
            self.clear(cx);
            self.image = image(frame.size.width(), frame.size.height(), frame.pixels);
            self.awaiting_frame = self.image.is_none();
        }
        self.health.need_frame(now, self.awaiting_frame);
        changed || stalled != self.stalled()
    }
}

pub struct Comparison {
    pub panes: Vec<Pane>,
    engines: Adapters,
    pub focus: usize,
    pub zoom: u16,
    area: Rect,
    scale: f32,
    page_size: PageSize,
    pub char_key: Option<(u16, u32)>,
    pub edited: bool,
    pub site_input: bool,
    sample_armed: bool,
    inspection: Option<Inspection>,
    gathering: Option<difference::Gathering>,
    capture_failed: bool,
    original: String,
    start: Instant,
    mismatch: Option<Instant>,
    was_ready: bool,
    replay: Replay,
    pressed: Option<usize>,
    pointer: Option<usize>,
}

impl Comparison {
    pub fn new(
        url: String,
        engines: Adapters,
        leader: usize,
        bounds: Rect,
        scale: f32,
    ) -> Option<Self> {
        Self::at_size(url, engines, leader, bounds, scale, PageSize::default())
    }

    pub fn at_size(
        url: String,
        engines: Adapters,
        leader: usize,
        bounds: Rect,
        scale: f32,
        page_size: PageSize,
    ) -> Option<Self> {
        if page_size.dimensions().is_some() && !Self::resizable(engines) {
            return None;
        }
        let count = engines.available().count();
        let replay = Replay::new(count, leader)?;
        let panes = engines
            .available()
            .enumerate()
            .map(|(index, engine)| {
                Pane::new(
                    engine,
                    &url,
                    page_size.cell(bounds, index, count),
                    scale,
                    engines.guide(),
                    page_size,
                )
            })
            .collect();
        #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
        let site_input = engines.guide() && mellow_host::standalone_ladybird_site(&url);
        #[cfg(not(all(target_os = "linux", feature = "ladybird-site")))]
        let site_input = false;
        Some(Self {
            engines,
            panes,
            site_input,
            sample_armed: false,
            inspection: None,
            gathering: None,
            capture_failed: false,
            original: url,
            start: Instant::now(),
            focus: leader,
            zoom: 100,
            area: bounds,
            scale,
            page_size,
            char_key: None,
            mismatch: None,
            was_ready: false,
            replay,
            pressed: None,
            pointer: None,
            edited: false,
        })
    }

    pub fn restart(&mut self, bounds: Rect, scale: f32, cx: &mut App) {
        self.close(cx);
        *self = Self::at_size(
            self.original.clone(),
            self.engines,
            self.leader(),
            bounds,
            scale,
            self.page_size,
        )
        .expect("preserve a valid engine selection");
    }

    /// Replace a dead process only. The address is the original GET, never
    /// a redirect, submission or URL read from another engine. Keep live
    /// pages, drafts, zoom and size. Linking always requires a new decision.
    pub fn retry_failed(&mut self, index: usize, cx: &mut App) {
        if self.inspecting()
            || self.pressed.is_some()
            || !self.panes.get(index).is_some_and(|p| p.failed)
        {
            return;
        }
        self.pause(index, Reason::Interrupted);
        // A separate mismatch or a sensitive control still needs an
        // explicit choice even if a different pane failed afterwards.
        if self
            .stopped()
            .is_some_and(|s| s.pane == index && s.reason == Reason::Interrupted)
        {
            self.separate();
        }
        self.sample_armed = false;
        self.capture_failed = false;
        self.mismatch = None;
        if self.pointer == Some(index) {
            self.pointer = None;
        }
        let cell = self.page_size.cell(self.area, index, self.panes.len());
        let pane = &mut self.panes[index];
        pane.close(cx);
        *pane = Pane::new(
            pane.engine,
            &self.original,
            cell,
            self.scale,
            self.engines.guide(),
            self.page_size,
        );
        if self.zoom != 100 {
            pane.zoom(self.zoom);
        }
    }

    pub fn close(&mut self, cx: &mut App) {
        self.exit_inspection(cx);
        for pane in &mut self.panes {
            pane.close(cx);
        }
    }
    pub fn leader(&self) -> usize {
        self.replay.leader()
    }
    pub fn mismatch_point(&self) -> Option<Point> {
        self.replay
            .mismatch_point()
            .filter(|_| self.panes.iter().all(Pane::ready))
    }
    pub fn stopped(&self) -> Option<Stopped> {
        self.replay.stopped()
    }
    pub fn linked(&self) -> bool {
        self.stopped().is_none()
    }
    pub fn guide_only(&self) -> bool {
        self.engines.guide() && !self.site_input
    }
    pub fn can_link(&self) -> bool {
        self.panes.iter().all(Pane::ready) && self.diverged().is_none()
    }

    pub fn return_step(&self) -> Option<ReturnStep> {
        if self.linked()
            || self.inspecting()
            || self.pressed.is_some()
            || self.engines.guide()
            || self
                .panes
                .iter()
                .any(|pane| pane.loading || !pane.presented())
        {
            return None;
        }
        let mut entries = [0; 4];
        for (i, pane) in self.panes.iter().enumerate() {
            *entries.get_mut(i)? = pane.entry;
        }
        Some(ReturnStep {
            comparison: self.start,
            entries,
        })
    }

    /// Keep each test profile. Reissue only the starting GET, never a form,
    /// the current leader's address or a redirect from one of the panes.
    pub fn return_to_start(&mut self, step: ReturnStep) {
        if self.return_step() != Some(step) {
            return;
        }
        self.separate();
        self.focus = self.leader();
        self.pointer = None;
        self.char_key = None;
        self.mismatch = None;
        for pane in &mut self.panes {
            pane.port.reset();
            pane.text_focus.reset();
            pane.loading = true;
            pane.shared = false;
            pane.web(Web::Load(self.original.clone()));
        }
    }
    pub fn interactive(&self, pane: usize) -> bool {
        if self.inspecting() {
            return false;
        }
        if self.linked() {
            pane == self.leader() && self.can_link()
        } else {
            !self.waiting() && self.panes[pane].presented()
        }
    }

    fn diverged(&self) -> Option<usize> {
        let leader = &self.panes[self.leader()].url;
        self.panes.iter().position(|pane| pane.url != *leader)
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn apply(&mut self, commands: Vec<Instruction>) {
        for Instruction { pane, command } in commands {
            self.panes[pane].send(command);
        }
    }
    pub fn pause(&mut self, pane: usize, reason: Reason) {
        self.sample_armed = false;
        if !self.linked() {
            return;
        }
        let commands = self.replay.stop(pane, reason);
        self.apply(commands);
        self.pressed = None;
        self.char_key = None;
        self.pointer = None;
    }
    pub fn waiting(&self) -> bool {
        self.replay.needs_decision()
    }
    pub fn separate(&mut self) {
        self.pause(self.leader(), Reason::Paused);
        self.replay.separate();
    }
    pub fn choose_leader(&mut self, pane: usize, was_linked: bool) {
        // The last painted row can still receive a click after a mismatch.
        if self.linked() == was_linked {
            self.resume(pane);
        }
    }

    pub fn resume(&mut self, leader: usize) {
        // A release can be waiting on the other panes after the physical
        // button is up. Switching leaders would discard it with the probes.
        if self.inspecting()
            || self.pressed.is_some()
            || !self.can_link()
            || self.linked() && !self.replay.settled()
        {
            return;
        }
        self.pause(self.leader(), Reason::Paused);
        if self.replay.resume(leader) {
            self.focus = leader;
            self.mismatch = None;
            self.char_key = None;
            for pane in &mut self.panes {
                pane.text_focus.reset();
                pane.web(Web::Focus(true));
            }
        }
    }
    fn invalidate(&mut self, pane: usize, reason: Reason) {
        self.gathering = None;
        self.capture_failed = false;
        // An armed click is not a normal press. Require a new decision if
        // the page moves before the field is chosen.
        if self.sample_armed {
            self.pause(pane, reason);
            return;
        }
        if !self.linked()
            && let Some(pressed) = self.pressed.take()
        {
            self.panes[pressed].send(Command::Cancel);
        }
        let commands = self.replay.invalidate(pane, reason);
        self.apply(commands);
        if !self.linked() {
            self.pressed = None;
        }
    }
    fn resizable(engines: Adapters) -> bool {
        // AppKit still lays out the WKWebView at its displayed dimensions.
        !(cfg!(target_os = "macos") && engines.supports("WebKit"))
    }

    pub fn page_size(&self) -> Option<PageSize> {
        Self::resizable(self.engines).then_some(self.page_size)
    }

    pub fn set_page_size(&mut self, size: PageSize) -> bool {
        if self.inspecting() || !Self::resizable(self.engines) {
            return false;
        }
        if size != self.page_size {
            self.page_size = size;
            self.resize(self.area, self.scale);
        }
        true
    }

    pub fn resize(&mut self, bounds: Rect, scale: f32) {
        self.area = bounds;
        self.scale = scale;
        let count = self.panes.len();
        for n in 0..count {
            let (b, caption, size) = self
                .page_size
                .layout(self.page_size.cell(bounds, n, count), scale);
            self.panes[n].caption = caption;
            if self.panes[n].size != size || self.panes[n].bounds != b {
                self.invalidate(n, Reason::Layout);
                let pane = &mut self.panes[n];
                pane.bounds = b;
                pane.port.reset();
                pane.resize(size);
            }
        }
    }
    pub fn change_zoom(&mut self, delta: i16) {
        self.set_zoom(next_zoom(self.zoom, delta));
    }

    pub fn set_zoom(&mut self, percent: u16) {
        let zoom = percent.clamp(50, 200);
        if self.inspecting() || zoom == self.zoom {
            return;
        }
        self.invalidate(self.leader(), Reason::Layout);
        self.zoom = zoom;
        for pane in &mut self.panes {
            pane.zoom(self.zoom);
        }
    }

    pub fn poll(&mut self, cx: &mut App) -> bool {
        let before = self.stopped();
        let mut events = Vec::new();
        let mut changed = false;
        for (i, pane) in self.panes.iter_mut().enumerate() {
            changed |= pane.poll(&mut events, i, cx);
        }
        let mut answers = Vec::new();
        // Drain navigation and prompt events from every pane before
        // committing any pending gesture. IPC arrival order is unrelated.
        for (i, event) in events {
            match event {
                Event::Compared(reply) => {
                    if !self.panes[i].measurement.accept(reply) {
                        answers.push((i, reply));
                        continue;
                    }
                }
                Event::Address {
                    url,
                    share,
                    same_document,
                } => {
                    self.invalidate(i, Reason::Page);
                    let pane = &mut self.panes[i];
                    pane.port.reset();
                    pane.entry = pane.entry.wrapping_add(1);
                    if !same_document {
                        pane.edited = false;
                        pane.measurement = Measurement::new(Instant::now());
                        pane.text_focus.reset();
                    }
                    pane.url = url;
                    pane.shared = share;
                    if !share {
                        self.pause(i, Reason::Sensitive);
                    }
                }
                Event::Loading {
                    running,
                    back,
                    forward,
                } => {
                    self.panes[i].back = back;
                    self.panes[i].forward = forward;
                    if running {
                        self.invalidate(i, Reason::Page);
                        self.panes[i].measurement = Measurement::new(Instant::now());
                    }
                    self.panes[i].loading = running;
                }
                #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
                Event::Title { url, title }
                    if url == self.original && mellow_host::guide::port(&url).is_some() =>
                {
                    self.panes[i].guide = guide::Report::parse(&title);
                }
                Event::Version(v) => self.panes[i].version = v,
                Event::Cursor(pointer) => self.panes[i].cursor = cursor(pointer),
                Event::Edited => {
                    self.panes[i].edited = true;
                    self.edited = true;
                }
                Event::CompositionBounds { x, y, height } => {
                    self.panes[i].text_focus.place(x, y, height)
                }
                Event::Failure { .. } => {
                    self.panes[i].failed = true;
                    self.panes[i].close(cx);
                    self.pause(i, Reason::Interrupted);
                }
                Event::Fullscreen(true) => {
                    self.panes[i].web(Web::ExitFullscreen);
                    self.pause(i, Reason::Prompt);
                }
                Event::InputInterrupted => self.pause(i, Reason::Interrupted),
                // Standalone hosts deny privileged requests. Do not treat
                // them as actions to replay in another browser.
                Event::Refused
                | Event::Open { .. }
                | Event::Capture(_)
                | Event::Upload(_)
                | Event::Download(_)
                | Event::Dialog(_) => self.pause(i, Reason::Prompt),
                _ => continue,
            }
            changed = true;
        }
        let now = Instant::now();
        for pane in &mut self.panes {
            if pane.ready()
                && let Some(query) = pane.measurement.query(now, &mut self.replay)
            {
                pane.web(Web::Compare(query));
            }
        }
        if let Some(i) = self
            .panes
            .iter()
            .position(|p| p.interrupts_link(self.was_ready))
        {
            self.pause(i, Reason::Interrupted);
        }
        self.check_mismatch(now);
        if self.linked() && self.can_link() {
            self.was_ready = true;
            for (i, reply) in answers {
                let commands = self.replay.answer(self.now(), i, reply);
                self.apply(commands);
            }
            let commands = self.replay.tick(self.now());
            self.apply(commands);
        }
        changed |= self.poll_capture(now);
        if self.stopped() != before {
            self.sample_armed = false;
            self.pressed = None;
            self.pointer = None;
            self.char_key = None;
            changed = true;
        }
        changed
    }

    fn check_mismatch(&mut self, now: Instant) {
        if self.linked()
            && self.panes.iter().all(Pane::ready)
            && let Some(index) = self.diverged()
        {
            // A click can commit at slightly different times in each engine.
            // Suppress input throughout the gap. Never navigate the slower pane.
            if now.saturating_duration_since(*self.mismatch.get_or_insert(now))
                >= Duration::from_millis(450)
            {
                self.pause(index, Reason::Page);
            }
        } else {
            self.mismatch = None;
        }
    }

    fn gesture(&mut self, pane: usize, at: Point, action: Action) {
        let gesture = Gesture { at, action };
        if self.linked() {
            if !self.can_link() {
                if action != Action::Motion {
                    self.pause(pane, Reason::Page);
                }
                return;
            }
            let commands = self.replay.input(self.now(), pane, gesture);
            self.apply(commands);
            if !self.linked() {
                self.pressed = None;
            }
        } else if !self.waiting() {
            self.panes[pane].send(Command::Deliver(gesture));
        }
    }

    pub fn navigate_key(&mut self, key: Key) {
        let leader = self.leader();
        if self.linked() && self.interactive(leader) {
            self.gesture(leader, Point::default(), Action::Navigation(key));
        }
    }

    pub fn text_focus(&self) -> Option<&TextFocus> {
        let pane = &self.panes[self.focus];
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if pane.native.is_some() {
            // The input overlay only supplies checked gestures to AppKit.
            return None;
        }
        (!self.inspecting()
            && !self.linked()
            && !self.waiting()
            && (pane.engine != "Ladybird" || !self.guide_only())
            && !pane.failed
            && !pane.stalled())
        .then_some(&pane.text_focus)
    }

    pub fn cancel_composition(&self, session: &std::sync::Weak<()>) {
        for pane in &self.panes {
            if pane.text_focus.session().ptr_eq(session) {
                pane.web(Web::CancelComposition);
            }
        }
    }

    pub fn select_pane(&mut self, pane: usize) {
        if self.linked()
            || pane >= self.panes.len()
            || pane == self.focus
            || self.pressed.is_some()
            || !self.interactive(pane)
        {
            return;
        }
        let prior = &mut self.panes[self.focus];
        prior.web(Web::CancelComposition);
        prior.text_focus.reset();
        self.char_key = None;
        self.focus = pane;
    }

    /// Back and Forward are browser controls. Use the selected engine's
    /// history only, even when both pages happen to show the same URL.
    pub fn history(&self, forward: bool) -> Option<HistoryStep> {
        let pane = &self.panes[self.focus];
        let available = if forward { pane.forward } else { pane.back };
        if !available
            || !self.interactive(self.focus)
            || pane.loading
            || self.pressed.is_some()
            || self.choosing_field()
        {
            return None;
        }
        Some(HistoryStep {
            pane: self.focus,
            entry: pane.entry,
            forward,
            edited: pane.edited,
        })
    }

    pub fn travel(&mut self, step: HistoryStep) {
        if self.history(step.forward) != Some(step) {
            return;
        }
        self.separate();
        self.char_key = None;
        let pane = &mut self.panes[step.pane];
        pane.text_focus.reset();
        pane.web(if step.forward {
            Web::Forward
        } else {
            Web::Back
        });
    }

    pub fn independent(&self, action: Web) {
        if self.inspecting() || self.linked() || self.waiting() {
            return;
        }
        let pane = &self.panes[self.focus];
        if self.guide_only()
            && pane.engine == "Ladybird"
            && !matches!(
                action,
                Web::Key {
                    code: 9 | 35..=40,
                    ..
                }
            )
        {
            return;
        }
        pane.web(action);
    }

    pub fn motion(&mut self, pos: Pos) {
        if self.waiting() || self.inspecting() {
            return;
        }
        let next = self.panes.iter().position(|p| p.bounds.contains(&pos));
        let target = next.filter(|i| self.interactive(*i));
        if let Some(pressed) = self.pressed
            && target != Some(pressed)
        {
            if self.linked() {
                self.pause(pressed, Reason::Layout);
            } else {
                self.panes[pressed].send(Command::Cancel);
                self.pressed = None;
            }
            return;
        }
        if self.pointer != target {
            if let Some(old) = self.pointer {
                for (i, pane) in self.panes.iter_mut().enumerate() {
                    if i == old || self.replay.stopped().is_none() {
                        pane.port.reset();
                        pane.web(Web::Leave);
                    }
                }
            }
            self.pointer = target;
        }
        if let Some(i) = target
            && let Some(at) = self.panes[i].point(pos)
        {
            self.gesture(i, at, Action::Motion);
        }
    }

    pub fn sample_available(&self) -> bool {
        self.linked() && !self.inspecting() && self.pressed.is_none() && !self.guide_only()
    }
    pub fn choosing_field(&self) -> bool {
        self.sample_armed
    }
    pub fn toggle_sample(&mut self) {
        self.sample_armed = !self.sample_armed && self.sample_available() && self.can_link();
    }
    fn sample_at(&mut self, pos: Pos) -> bool {
        let leader = self.leader();
        if !self.sample_available() || !self.can_link() {
            return false;
        }
        let Some(at) = self.panes[leader].point(pos) else {
            return false;
        };
        let requests = self.replay.sample_text(self.now(), leader, at);
        self.apply(requests);
        self.linked()
    }

    pub fn press(&mut self, pane: usize, pos: Pos) {
        if !self.interactive(pane) {
            return;
        }
        if std::mem::take(&mut self.sample_armed) {
            // Do not set pressed. The corresponding physical mouse-up
            // must not be delivered to any of the pages.
            if !self.sample_at(pos) {
                self.pause(pane, Reason::Interrupted);
            }
            return;
        }
        if let Some(at) = self.panes[pane].point(pos) {
            self.panes[pane].text_focus.reset();
            self.focus = pane;
            self.char_key = None;
            self.pressed = Some(pane);
            self.gesture(pane, at, Action::Press);
        }
    }

    pub fn release(&mut self, pos: Pos) {
        if let Some(i) = self.pressed.take() {
            if let Some(at) = self.panes[i].point(pos) {
                self.gesture(i, at, Action::Release);
            } else if self.linked() {
                self.pause(i, Reason::Layout);
            } else {
                self.panes[i].send(Command::Cancel);
            }
        }
    }

    pub fn scroll(&mut self, pane: usize, pos: Pos, dx: i16, dy: i16) {
        if !self.interactive(pane) {
            return;
        }
        if (dx != 0 || dy != 0)
            && let Some(at) = self.panes[pane].point(pos)
        {
            self.gesture(pane, at, Action::Wheel { dx, dy });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_start_blocks_input_until_ready_but_a_later_stall_requires_a_decision() {
        let bounds = rect(11., 7., 320., 460.);
        let mut pane = Pane::new("Test", "", bounds, 1., false, PageSize::default());
        assert!(pane.interrupts_link(false)); // No renderer was found.
        pane.failed = false;
        let start = Instant::now();
        for n in 0..=10 {
            pane.health.need_frame(start + Duration::from_secs(n), true);
        }
        assert!(pane.stalled());
        assert!(!pane.ready());
        assert!(!pane.interrupts_link(false));
        pane.image = image(1, 1, vec![0; 4]);
        pane.awaiting_frame = false;
        pane.shared = true;
        pane.loading = false;
        assert!(!pane.ready());
        pane.health
            .need_frame(start + Duration::from_secs(11), false);
        assert!(pane.ready());
        for n in 12..=22 {
            pane.health.check(start + Duration::from_secs(n), true);
        }
        assert!(pane.interrupts_link(true));
        assert!(!pane.ready());
    }

    #[test]
    fn resize_requires_a_fresh_frame_before_a_hit_can_be_replayed() {
        let bounds = rect(11., 7., 320., 460.);
        let mut pane = Pane::new("Test", "", bounds, 1., false, PageSize::default());
        pane.shared = true;
        pane.loading = false;
        pane.failed = false;
        pane.image = image(1, 1, vec![0; 4]);
        pane.awaiting_frame = false;
        let size = pane.size;
        pane.resize(size);
        assert!(pane.ready());
        pane.measurement.size = Some(mellow_host::compare::Viewport {
            width: 320.try_into().unwrap(),
            height: 434.try_into().unwrap(),
        });
        assert_eq!(pane.css_viewport(), Some((320, 434)));
        pane.resize(size.scaled(2.));
        assert!(pane.image.is_some());
        assert!(!pane.ready());
        // Moving back before either resize was painted still requires
        // another frame, even when the displayed dimensions match.
        pane.resize(size);
        assert!(!pane.ready());
        pane.awaiting_frame = false;
        assert!(pane.ready());
        assert_eq!(pane.css_viewport(), None);
    }

    #[test]
    fn zoom_holds_input_until_a_new_frame_at_the_same_pixel_size() {
        let mut pane = Pane::new(
            "Test",
            "",
            rect(0., 0., 720., 486.),
            1.5,
            false,
            PageSize::default(),
        );
        pane.shared = true;
        pane.loading = false;
        pane.failed = false;
        pane.image = image(1, 1, vec![0; 4]);
        pane.awaiting_frame = false;
        assert!(pane.ready());
        let original = pane.size;
        pane.zoom(125);
        assert!(pane.image.is_some());
        assert_eq!(pane.size, original);
        assert!(!pane.ready());
        pane.zoom(100);
        assert!(!pane.ready());
        pane.awaiting_frame = false;
        assert!(pane.ready());
    }

    #[test]
    fn presets_include_quarter_scales_in_both_directions() {
        assert_eq!(next_zoom(50, -10), 50);
        assert_eq!(next_zoom(200, 10), 200);
        let mut value = 50;
        let mut stops = vec![value];
        while value < 200 {
            let next = next_zoom(value, 10);
            assert!(next > value);
            assert_eq!(next_zoom(next, -10), value);
            assert_eq!(next_zoom(next, 0), 100);
            stops.push(next);
            value = next;
        }
        for quarter in [75, 100, 125, 150, 175] {
            assert!(stops.contains(&quarter));
        }
    }

    #[test]
    fn label_is_never_an_input_target_for_the_page() {
        for h in 119..=780 {
            let cell = rect(233., 17., 355., h as f32);
            let (page, legend) = label(cell);
            assert_eq!(page.size.width, cell.size.width);
            assert_eq!(page.top(), cell.top());
            if let Some(legend) = legend {
                assert!(f32::from(page.size.height) >= 120.);
                assert_eq!(legend.top(), page.bottom());
                assert_eq!(legend.bottom(), cell.bottom());
                assert!(!page.contains(&legend.origin));
                assert!(!page.contains(&legend.center()));
            } else {
                assert!(h < 138);
                assert_eq!(page, cell);
            }
        }
    }

    #[test]
    fn four_panes_use_a_grid_on_a_small_display() {
        let area = rect(232., 7., 710., 558.);
        let [a, b, c, d] = std::array::from_fn(|i| split(area, i, 4));
        assert_eq!(a, rect(232., 7., 352., 276.));
        assert_eq!(b, rect(590., 7., 352., 276.));
        assert_eq!(c, rect(232., 289., 352., 276.));
        assert_eq!(d, rect(590., 289., 352., 276.));
        let wide = rect(232., 7., 1581., 746.);
        assert_eq!(split(wide, 3, 4).top(), wide.top());
    }

    #[test]
    fn a_short_screen_can_stack_three_panes_instead_of_squashing_the_page() {
        let area = rect(210., 7., 460., 426.);
        let third = split(area, 2, 3);
        assert_eq!(third, rect(210., 295., 460., 138.));
    }

    #[test]
    fn comparison_never_gives_one_engine_an_extra_pixel() {
        for w in 311..1400 {
            let area = rect(7., 11., w as f32, 811.);
            for count in [2, 3, 4] {
                for n in 1..count {
                    let a = split(area, n - 1, count);
                    let b = split(area, n, count);
                    assert_eq!(a.size, b.size);
                    assert!(a.right() < b.left() || a.bottom() < b.top());
                    assert!(b.right() <= area.right() && b.bottom() <= area.bottom());
                }
            }
        }
    }

    #[derive(Clone, Default)]
    struct RecordedHost {
        web: Arc<std::sync::Mutex<Vec<Web>>>,
        inputs: Arc<std::sync::Mutex<Vec<Input>>>,
    }

    impl RecordedHost {
        fn take_web(&self) -> Vec<Web> {
            std::mem::take(&mut self.web.lock().unwrap())
        }

        fn take_inputs(&self) -> Vec<Input> {
            std::mem::take(&mut self.inputs.lock().unwrap())
        }
    }

    impl Host for RecordedHost {
        fn web(&self, action: Web) {
            self.web.lock().unwrap().push(action);
        }
        fn send(&mut self, input: Input) {
            self.inputs.lock().unwrap().push(input);
        }
        fn take_frame(&self) -> Option<mellow_host::Frame> {
            None
        }
        fn error(&self) -> Option<String> {
            None
        }
        fn frozen(&self) -> bool {
            false
        }
        fn freeze(&self, _frozen: bool) {}
        fn stop(&self) {}
    }

    fn test_scene(ready: bool) -> (Comparison, [RecordedHost; 2]) {
        let area = rect(0., 0., 720., 486.);
        let page_size = PageSize::default();
        let hosts = [RecordedHost::default(), RecordedHost::default()];
        let panes = hosts
            .iter()
            .enumerate()
            .map(|(i, host)| {
                let mut pane = Pane::new(
                    "Test",
                    "https://example.test/",
                    page_size.cell(area, i, 2),
                    1.,
                    false,
                    page_size,
                );
                pane.failed = false;
                pane.host = Some(Box::new(host.clone()));
                pane.url = "https://example.test/".into();
                if ready {
                    pane.shared = true;
                    pane.loading = false;
                    pane.image = image(1, 1, vec![0; 4]);
                    pane.awaiting_frame = false;
                }
                pane
            })
            .collect();
        let scene = Comparison {
            panes,
            engines: Adapters(0),
            focus: 0,
            zoom: 100,
            area,
            scale: 1.,
            page_size,
            char_key: None,
            edited: false,
            site_input: false,
            sample_armed: false,
            inspection: None,
            gathering: None,
            capture_failed: false,
            original: "https://example.test/".into(),
            start: Instant::now(),
            mismatch: None,
            was_ready: ready,
            replay: Replay::new(2, 0).unwrap(),
            pressed: None,
            pointer: None,
        };
        (scene, hosts)
    }

    #[test]
    fn returning_reuses_each_host_without_replaying_a_redirect_or_a_form() {
        let (mut scene, hosts) = test_scene(true);
        assert!(scene.return_step().is_none());
        scene.panes[0].url = "https://example.test/receipt".into();
        scene.panes[0].edited = true;
        scene.panes[0].shared = false;
        scene.panes[1].url = "https://other.test/callback".into();
        scene.pause(1, Reason::Page);
        assert!(!scene.can_link());
        let stale = scene.return_step().unwrap();
        scene.panes[1].entry += 1;
        scene.return_to_start(stale);
        assert!(hosts.iter().all(|h| h.take_web().is_empty()));
        let step = scene.return_step().unwrap();
        scene.return_to_start(step);
        scene.return_to_start(step);
        assert!(!scene.waiting());
        assert!(!scene.linked());
        assert!(scene.return_step().is_none());
        for host in &hosts {
            assert!(matches!(host.take_web().as_slice(),
                [Web::Load(url)] if url == "https://example.test/"));
        }
        for pane in &mut scene.panes {
            pane.url = scene.original.clone();
            pane.loading = false;
        }
        scene.resume(0);
        assert!(!scene.linked());
        for pane in &mut scene.panes {
            pane.shared = true;
        }
        assert!(scene.can_link());
        assert!(!scene.linked());
        scene.resume(1);
        assert!(scene.linked());
        assert_eq!(scene.leader(), 1);
    }

    #[test]
    fn returning_needs_idle_live_panes() {
        let (mut scene, _) = test_scene(true);
        scene.separate();
        scene.pressed = Some(0);
        assert!(scene.return_step().is_none());
        scene.pressed = None;
        scene.panes[0].failed = true;
        assert!(scene.return_step().is_none());
        scene.panes[0].failed = false;
        scene.panes[1].loading = true;
        assert!(scene.return_step().is_none());
        scene.panes[1].loading = false;
        assert!(scene.return_step().is_some());
    }

    #[test]
    fn history_only_moves_the_focused_pane_after_separating() {
        let (mut scene, hosts) = test_scene(true);
        assert!(scene.history(false).is_none());
        scene.panes[1].back = true;
        scene.panes[1].edited = true;
        scene.resume(1);
        for host in &hosts {
            host.take_web();
        }
        let step = scene.history(false).unwrap();
        assert!(step.edited);
        assert!(scene.history(true).is_none());
        scene.panes[1].entry += 1;
        scene.travel(step);
        assert!(scene.linked());
        assert!(hosts[1].take_web().is_empty());

        scene.travel(scene.history(false).unwrap());
        assert!(!scene.linked());
        assert!(!scene.waiting());
        assert!(matches!(hosts[1].take_web().as_slice(), [Web::Back]));
        assert!(hosts[0].take_web().is_empty());
        scene.panes[1].forward = true;
        scene.panes[1].loading = true;
        assert!(scene.history(true).is_none());
        scene.panes[1].loading = false;
        let pending = scene.history(true).unwrap();
        scene.select_pane(0);
        assert_eq!(scene.focus, 0);
        hosts[1].take_web();
        scene.travel(pending);
        assert!(hosts[1].take_web().is_empty());
        scene.select_pane(1);
        hosts[0].take_web();
        scene.travel(pending);
        assert!(matches!(hosts[1].take_web().as_slice(), [Web::Forward]));
        assert!(hosts[0].take_web().is_empty());
    }

    #[test]
    fn navigation_keys_wait_for_initial_load_and_new_frames_without_claiming_address_mismatch() {
        let all_keys = [
            Key::Tab,
            Key::BackTab,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
        ];

        // Initial load: both addresses match, but panes are still loading and awaiting first frame.
        let (mut loading_scene, hosts) = test_scene(false);
        assert!(loading_scene.linked());
        assert!(!loading_scene.can_link());
        assert!(!loading_scene.interactive(0));
        let center = loading_scene.panes[0].bounds.center();
        loading_scene.press(0, center);
        loading_scene.scroll(0, center, 0, 120);
        for key in all_keys {
            loading_scene.navigate_key(key);
        }
        assert_eq!(loading_scene.stopped(), None);
        assert!(loading_scene.linked());
        assert!(loading_scene.replay.settled());
        assert!(hosts[0].take_web().is_empty());
        assert!(hosts[1].take_web().is_empty());
        assert!(hosts[0].take_inputs().is_empty());
        assert!(hosts[1].take_inputs().is_empty());

        // Ready pair after zoom or resize: both addresses still match, awaiting a fresh frame.
        let (mut scene, hosts) = test_scene(true);
        assert!(scene.can_link());
        scene.set_zoom(125);
        let _ = hosts[0].take_web();
        let _ = hosts[1].take_web();
        assert!(scene.linked());
        assert!(!scene.can_link());
        for key in all_keys {
            scene.navigate_key(key);
        }
        assert_eq!(scene.stopped(), None);
        assert!(scene.linked());
        assert!(hosts[0].take_web().is_empty());
        assert!(hosts[1].take_web().is_empty());

        // After resize while ready, navigation keys also wait for the new frame.
        for pane in &mut scene.panes {
            pane.awaiting_frame = false;
        }
        assert!(scene.can_link());
        scene.resize(rect(0., 0., 840., 520.), 1.);
        let _ = hosts[0].take_inputs();
        let _ = hosts[1].take_inputs();
        assert!(scene.linked());
        assert!(!scene.can_link());
        for key in all_keys {
            scene.navigate_key(key);
        }
        assert_eq!(scene.stopped(), None);
        assert!(scene.linked());
        assert!(hosts[0].take_web().is_empty());
        assert!(hosts[1].take_web().is_empty());

        // Once the new frames arrive, navigation keys probe the leader again.
        for pane in &mut scene.panes {
            pane.awaiting_frame = false;
        }
        assert!(scene.can_link());
        scene.navigate_key(Key::Tab);
        assert_eq!(scene.stopped(), None);
        assert!(!scene.replay.settled());
        let sent = hosts[0].take_web();
        assert!(matches!(
            sent.as_slice(),
            [Web::Compare(probe)] if probe.purpose == mellow_host::compare::Purpose::Keyboard
        ));
        assert!(hosts[1].take_web().is_empty());
    }

    #[test]
    fn real_mismatch_pending_gestures_sensitive_timeout_and_independent_keys_stay_intact() {
        use mellow_host::compare::{Purpose, Reply};

        // Real address mismatch still suppresses input during the grace window,
        // then pauses with Reason::Page on the diverged pane.
        let (mut scene, hosts) = test_scene(true);
        scene.panes[1].url = "https://example.test/other".into();
        let t0 = Instant::now();
        scene.check_mismatch(t0);
        assert!(scene.linked());
        assert!(!scene.interactive(0));
        scene.navigate_key(Key::Tab);
        assert_eq!(scene.stopped(), None);
        assert!(hosts[0].take_web().is_empty());
        scene.check_mismatch(t0 + Duration::from_millis(450));
        assert_eq!(
            scene.stopped(),
            Some(Stopped {
                pane: 1,
                reason: Reason::Page,
            })
        );

        // A pending keyboard gesture still stops with Reason::Page on navigation.
        let (mut scene, hosts) = test_scene(true);
        scene.navigate_key(Key::Down);
        let probe = match hosts[0].take_web().as_slice() {
            [Web::Compare(probe)] => *probe,
            other => panic!("expected one keyboard probe, got {other:?}"),
        };
        assert_eq!(probe.purpose, Purpose::Keyboard);
        scene.invalidate(1, Reason::Page);
        assert_eq!(
            scene.stopped(),
            Some(Stopped {
                pane: 1,
                reason: Reason::Page,
            })
        );

        // Sensitive control reply during a linked navigation key pauses with Reason::Sensitive.
        let (mut scene, hosts) = test_scene(true);
        scene.navigate_key(Key::Tab);
        let probe = match hosts[0].take_web().as_slice() {
            [Web::Compare(probe)] => *probe,
            other => panic!("expected one keyboard probe, got {other:?}"),
        };
        let now = scene.now();
        let commands = scene
            .replay
            .answer(now, 0, Reply::stopped(probe.id, Reason::Sensitive));
        scene.apply(commands);
        assert_eq!(
            scene.stopped(),
            Some(Stopped {
                pane: 0,
                reason: Reason::Sensitive,
            })
        );
        // While awaiting a decision, independent input stays blocked.
        let key_event = Web::Key {
            code: 9,
            modifiers: 0,
            text: String::new(),
            down: true,
        };
        scene.independent(key_event.clone());
        assert!(hosts[0].take_web().is_empty());
        // Once separated, paused independent input reaches the focused pane only.
        scene.separate();
        scene.navigate_key(Key::Tab);
        assert!(hosts[0].take_web().is_empty());
        scene.independent(key_event);
        assert_eq!(hosts[0].take_web().len(), 1);
        assert!(hosts[1].take_web().is_empty());

        // Timeout on an unanswered linked navigation key still pauses with Reason::Timeout.
        let (mut scene, hosts) = test_scene(true);
        scene.navigate_key(Key::End);
        assert_eq!(hosts[0].take_web().len(), 1);
        let later = scene.now() + 700;
        let commands = scene.replay.tick(later);
        scene.apply(commands);
        assert_eq!(
            scene.stopped(),
            Some(Stopped {
                pane: 0,
                reason: Reason::Timeout,
            })
        );

        // A pending pointer press whose release arrives after readiness drops
        // still pauses rather than silently dropping the release.
        let (mut scene, _hosts) = test_scene(true);
        let center = scene.panes[0].bounds.center();
        scene.press(0, center);
        assert_eq!(scene.pressed, Some(0));
        scene.panes[1].awaiting_frame = true;
        scene.release(center);
        assert_eq!(
            scene.stopped(),
            Some(Stopped {
                pane: 0,
                reason: Reason::Page,
            })
        );
    }

    #[test]
    fn a_leader_click_before_a_mismatch_cannot_resume_input() {
        let (mut scene, _) = test_scene(true);
        assert!(scene.linked());
        scene.pause(1, Reason::Control);
        assert!(scene.can_link());
        scene.choose_leader(1, true);
        assert_eq!(scene.stopped().unwrap().reason, Reason::Control);
        assert_eq!(scene.leader(), 0);
        scene.choose_leader(1, false);
        assert!(scene.linked());
        assert_eq!(scene.leader(), 1);
    }

    #[test]
    fn leader_switch_preserves_a_released_click_with_pending_probes() {
        use mellow_host::compare::{Purpose, Reply, Sample, Target};

        let (mut scene, hosts) = test_scene(true);
        let at = scene.panes[0].bounds.center();
        scene.press(0, at);
        scene.release(at);
        assert!(scene.pressed.is_none());
        assert!(!scene.replay.settled());

        scene.resume(1);
        assert_eq!(scene.leader(), 0);
        assert!(scene.linked());

        for purpose in [Purpose::Press, Purpose::Release] {
            for (pane, host) in hosts.iter().enumerate() {
                let sent = host.take_web();
                let probe = match (purpose, sent.as_slice()) {
                    (Purpose::Press, [Web::Compare(probe)]) => probe,
                    (Purpose::Release, [Web::Click { down: true, .. }, Web::Compare(probe)]) => {
                        probe
                    }
                    _ => panic!("unexpected delivery in pane {pane}: {sent:?}"),
                };
                assert_eq!(probe.purpose, purpose);
                let reply = Reply::Hit {
                    id: probe.id,
                    result: Ok(Sample {
                        at: probe.at,
                        target: Target {
                            page: [1, 2],
                            node: [3, 4],
                            focus: [5, 6],
                            within: probe.at,
                            offset: 0,
                            anchor: None,
                            outer: None,
                        },
                    }),
                };
                let now = scene.now();
                let commands = scene.replay.answer(now, pane, reply);
                scene.apply(commands);
            }
        }
        for host in &hosts {
            assert!(matches!(
                host.take_web().as_slice(),
                [Web::Click { down: false, .. }]
            ));
        }
        assert!(scene.replay.settled());
        scene.resume(1);
        assert_eq!(scene.leader(), 1);
    }

    #[test]
    fn a_same_document_navigation_under_a_held_drag_lifts_each_button_once() {
        use mellow_host::compare::{Probe, Reply, Sample, Target};

        fn probe(host: &RecordedHost) -> Probe {
            match host.take_web().as_slice() {
                [Web::Compare(probe)] => *probe,
                other => panic!("expected one probe, got {other:?}"),
            }
        }
        // The page confirms the same control at the requested point.
        fn answer(scene: &mut Comparison, pane: usize, probe: Probe) -> bool {
            let target = Target {
                page: [1, 2],
                node: [3, 4],
                focus: [5, 6],
                within: probe.at,
                offset: 0,
                anchor: None,
                outer: None,
            };
            let reply = Reply::Hit {
                id: probe.id,
                result: Ok(Sample {
                    at: probe.at,
                    target,
                }),
            };
            let now = scene.now();
            let commands = scene.replay.answer(now, pane, reply);
            let acted = !commands.is_empty();
            scene.apply(commands);
            acted
        }

        // The physical mouse-up arrives after the navigation, or is
        // already queued behind the drag when the navigation arrives.
        for queued in [false, true] {
            let (mut scene, hosts) = test_scene(true);
            let start = scene.panes[0].bounds.center();
            let end = gpui::point(start.x + gpui::px(40.), start.y);
            let other = scene.panes[1].bounds.center();

            scene.press(0, start);
            assert!(answer(&mut scene, 0, probe(&hosts[0])));
            assert!(answer(&mut scene, 1, probe(&hosts[1])));
            for host in &hosts {
                assert!(matches!(
                    host.take_web().as_slice(),
                    [Web::Click { down: true, .. }]
                ));
                host.take_inputs();
            }

            // The leader confirms the drag. The other pane has not answered.
            scene.motion(end);
            assert!(answer(&mut scene, 0, probe(&hosts[0])));
            let late = probe(&hosts[1]);
            if queued {
                scene.release(end);
            }

            // What poll() does for Address { same_document: true } in pane 1.
            scene.invalidate(1, Reason::Page);
            scene.panes[1].port.reset();
            scene.panes[1].entry += 1;
            scene.panes[1].url = "https://example.test/#ship1".into();
            assert_eq!(
                scene.stopped(),
                Some(Stopped {
                    pane: 1,
                    reason: Reason::Page,
                })
            );
            assert_eq!(scene.pressed, None);
            // Each engine gets one button-up, outside the page.
            for host in &hosts {
                assert!(matches!(
                    host.take_web().as_slice(),
                    [Web::Click { down: false, .. }, Web::Leave]
                ));
                assert_eq!(host.take_inputs(), [Input::Motion(-20., -20.)]);
            }

            // Neither the late answer nor the mouse-up adds a second one.
            assert!(!answer(&mut scene, 1, late));
            scene.motion(other);
            scene.release(end);
            scene.release(other);
            for host in &hosts {
                assert!(host.take_web().is_empty());
                assert!(host.take_inputs().is_empty());
            }

            // The leader reaches the same address and pane 1 takes over.
            // The old release still reaches neither page.
            scene.panes[0].url = scene.panes[1].url.clone();
            scene.resume(1);
            assert!(scene.linked());
            assert_eq!(scene.leader(), 1);
            for host in &hosts {
                assert!(
                    host.take_web()
                        .iter()
                        .all(|action| matches!(action, Web::Focus(true)))
                );
            }
            scene.release(other);
            assert!(scene.linked());
            assert!(scene.replay.settled());
            for host in &hosts {
                assert!(host.take_web().is_empty());
                assert!(host.take_inputs().is_empty());
            }
        }
    }

    #[test]
    fn leader_guard_clears_after_hover_wheel_keyboard_and_timeout() {
        use mellow_host::compare::{Probe, Reply, Sample, Target};

        // Answer the outstanding probe in the leader, then in the follower.
        fn confirm(scene: &mut Comparison, hosts: &[RecordedHost; 2]) -> usize {
            let mut answered = 0;
            let leader = scene.leader();
            for pane in [leader, 1 - leader] {
                let probe: Option<Probe> =
                    hosts[pane].take_web().iter().find_map(|sent| match sent {
                        Web::Compare(probe) => Some(*probe),
                        _ => None,
                    });
                let Some(probe) = probe else { continue };
                let reply = Reply::Hit {
                    id: probe.id,
                    result: Ok(Sample {
                        at: probe.at,
                        target: Target {
                            page: [1, 2],
                            node: [3, 4],
                            focus: [5, 6],
                            within: probe.at,
                            offset: 0,
                            anchor: None,
                            outer: None,
                        },
                    }),
                };
                let now = scene.now();
                let commands = scene.replay.answer(now, pane, reply);
                scene.apply(commands);
                answered += 1;
            }
            answered
        }
        // What poll() does once the clock has moved on.
        fn later(scene: &mut Comparison, ms: u64) {
            scene.start = scene.start.checked_sub(Duration::from_millis(ms)).unwrap();
            let commands = scene.replay.tick(scene.now());
            scene.apply(commands);
        }
        fn refused(scene: &mut Comparison) {
            let leader = scene.leader();
            assert!(!scene.replay.settled());
            scene.resume(1 - leader);
            assert_eq!(scene.leader(), leader);
            assert!(scene.linked());
        }

        let (mut scene, hosts) = test_scene(true);
        let at = scene.panes[0].bounds.center();

        // A hover probe is outstanding while the pointer crosses the page.
        scene.motion(at);
        refused(&mut scene);
        assert_eq!(confirm(&mut scene, &hosts), 2);
        assert!(scene.replay.settled());

        // A wheel holds the guard through both scroll corrections.
        scene.scroll(0, at, 0, 80);
        refused(&mut scene);
        assert_eq!(confirm(&mut scene, &hosts), 2);
        refused(&mut scene);
        later(&mut scene, 300);
        refused(&mut scene);
        assert_eq!(confirm(&mut scene, &hosts), 2);
        refused(&mut scene);
        later(&mut scene, 250);
        assert_eq!(confirm(&mut scene, &hosts), 2);
        assert!(scene.replay.settled());
        assert!(scene.linked());

        // A navigation key waits for both pages like a click.
        scene.navigate_key(Key::Tab);
        refused(&mut scene);
        assert_eq!(confirm(&mut scene, &hosts), 2);
        assert!(scene.replay.settled());

        // With everything answered the leader changes at once.
        scene.resume(1);
        assert_eq!(scene.leader(), 1);
        assert!(scene.linked());
        for host in &hosts {
            host.take_web();
        }

        // A page that never answers ends the guard with the replay.
        let at = scene.panes[1].bounds.center();
        scene.motion(at);
        refused(&mut scene);
        later(&mut scene, 700);
        assert_eq!(
            scene.stopped(),
            Some(Stopped {
                pane: 1,
                reason: Reason::Timeout,
            })
        );
        scene.resume(0);
        assert!(scene.linked());
        assert_eq!(scene.leader(), 0);
    }
}
