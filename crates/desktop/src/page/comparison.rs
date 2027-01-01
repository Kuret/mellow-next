//! A linked comparison opens one page in several engines. The other panes
//! follow the one that leads, or repeat what the user does in it. Its panes use the same profiles as the tabs of this
//! Space. It cannot reach the session, shared layout, history or sync.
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

use super::{Adapters, Profile, TextFocus, cursor, health::Health, image, viewport};
use crate::layout::{GAP, Pos, Rect, rect};
use gpui::{App, CursorStyle, RenderImage};
use mellow_host::{
    ComparisonPort, DialogEvent, DialogReply, Edit, Host, Input, Size, Step, WebAction as Web,
    WebEvent as Event,
    compare::{
        Action, Command, Course, Follow, Gesture, Instruction, Key, Link, Mode, Place, Point,
        Reason, Replay, Stopped, Typed, Visit, opens_elsewhere,
    },
};
use std::{
    collections::BTreeMap,
    num::NonZeroU32,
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
    selection: String,
    /// Came from a plain GET, so it can load again elsewhere.
    shared: bool,
    entry: u64,
    back: bool,
    forward: bool,
    edited: bool,
    /// The last address reached was no longer the same page as the lead's.
    apart: bool,
}

/// Where a pane stands next to the one that leads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Standing {
    Leading,
    Following,
    /// Loading, or still looking for the control.
    Waiting,
    Elsewhere,
    /// Not opened, because the starting address may work only once.
    Held,
    /// Didn't find the cookie choice that was made in the leading pane.
    Missed,
    /// Missed something else, and gets no clicks and keys for now.
    LeftOut(Reason),
    Stopped,
}

/// A keystroke waits here until each page names its focused field. Only the
/// ticket number travels with the questions.
struct Stroke {
    lead: Web,
    others: Option<Web>,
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
        url: Option<&str>,
        cell: Rect,
        scale: f32,
        _embedded: bool,
        page_size: PageSize,
        profile: Option<Profile<'_>>,
    ) -> Self {
        let (bounds, caption, size) = page_size.layout(cell, scale);
        // The fixed test pages never join a profile. Neither does a
        // protected Space, which still compares in temporary ones.
        let shared = profile.filter(|_| !(_embedded && engine == "Ladybird"));
        // Without an address the engine starts at the first page it may open.
        let host = url.and_then(|url| match shared {
            Some(profile) => profile
                .open(|data| data.compare(engine, url.into(), size))
                .ok(),
            None => Self::temporary(engine, url, size, _embedded),
        });
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        let native = url
            .filter(|_| engine == "WebKit")
            .and_then(|url| macos::NativePane::new(url, _embedded));
        let failed = url.is_some() && host.is_none();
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
            loading: url.is_some(),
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
            selection: String::new(),
            shared: false,
            entry: 0,
            back: false,
            forward: false,
            edited: false,
            apart: false,
        }
    }

    fn temporary(engine: &str, url: &str, size: Size, _embedded: bool) -> Option<Box<dyn Host>> {
        match engine {
            "Gecko" => mellow_host::gecko_helper()
                .and_then(|path| mellow_host::browse_gecko(path, url.into(), size).ok()),
            // Only a protected Space gets here with a page of its own. Its
            // Chromium pane stays in memory.
            "Chromium" => mellow_host::compare_chromium(url.into(), size, !_embedded).ok(),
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
    /// Input with an answer is for the page that gave it, and no other.
    fn send(&mut self, command: Command, answer: Option<NonZeroU32>) {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &self.native {
            // A native pane never has a helper as well.
            return view.send(command, answer);
        }
        if let Some(host) = self.host.as_mut() {
            self.port.send(host.as_mut(), self.size, command, answer);
        }
    }
    fn bound(&self, answer: NonZeroU32, steps: Vec<Step>) {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &self.native {
            return view.refuse(answer);
        }
        if let Some(host) = self.host.as_ref() {
            host.bound(answer, steps);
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
    /// The closest point inside, for a button that comes up elsewhere.
    fn edge(&self, pos: Pos) -> Point {
        let local = pos - self.bounds.origin;
        let axis = |v: gpui::Pixels, full: gpui::Pixels| {
            (f64::from(f32::from(v)) / f64::from(f32::from(full))).clamp(0., 1.)
        };
        Point::from_ratio(
            axis(local.x, self.bounds.size.width),
            axis(local.y, self.bounds.size.height),
        )
        .unwrap_or_default()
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

    /// No engine runs here yet. One that stopped has failed.
    pub fn empty(&self) -> bool {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if self.native.is_some() {
            return false;
        }
        self.host.is_none() && !self.failed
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
        self.presented() && !self.loading
    }

    /// Only a page that came from a plain address is captured for Compare
    /// pixels. The result of a form stays out of it.
    fn comparable(&self) -> bool {
        self.ready() && self.shared
    }

    pub fn stalled(&self) -> bool {
        self.health.stalled().is_some()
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
    inspect_soon: Option<(bool, Instant)>,
    capture_failed: bool,
    original: String,
    start: Instant,
    replay: Replay,
    follow: Follow,
    /// The user has read what mirroring does, in this comparison.
    agreed: bool,
    strokes: BTreeMap<u32, Stroke>,
    ticket: u32,
    refused: Option<(usize, Instant)>,
    /// Panes that open now, after they did not get the starting address.
    opening: Vec<(usize, String)>,
    realign: Vec<(usize, Instant)>,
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
        profile: Option<Profile<'_>>,
    ) -> Option<Self> {
        Self::at_size(
            url,
            engines,
            leader,
            bounds,
            scale,
            PageSize::default(),
            profile,
        )
    }

    pub fn at_size(
        url: String,
        engines: Adapters,
        leader: usize,
        bounds: Rect,
        scale: f32,
        page_size: PageSize,
        mut profile: Option<Profile<'_>>,
    ) -> Option<Self> {
        if page_size.dimensions().is_some() && !Self::resizable(engines) {
            return None;
        }
        let count = engines.available().count();
        let mut replay = Replay::new(count, leader)?;
        let mut follow = Follow::new(count, leader);
        let everywhere = opens_elsewhere(&url);
        // Ladybird runs every script in the world of the page. What it says
        // about a field can't be trusted with what the user types.
        if engines.supports("Ladybird") {
            replay.keep_keys();
        }
        let panes = engines
            .available()
            .enumerate()
            .map(|(index, engine)| {
                let opens = everywhere || index == leader;
                if !opens {
                    follow.hold(index);
                }
                Pane::new(
                    engine,
                    opens.then_some(&*url),
                    page_size.cell(bounds, index, count),
                    scale,
                    engines.guide(),
                    page_size,
                    profile.as_mut().map(Profile::reborrow),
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
            inspect_soon: None,
            capture_failed: false,
            original: url,
            start: Instant::now(),
            focus: leader,
            zoom: 100,
            area: bounds,
            scale,
            page_size,
            char_key: None,
            replay,
            follow,
            agreed: false,
            strokes: BTreeMap::new(),
            ticket: 0,
            refused: None,
            opening: Vec::new(),
            realign: Vec::new(),
            pressed: None,
            pointer: None,
            edited: false,
        })
    }

    /// Open the starting address again, as a new comparison does. Sign-ins and
    /// cookies belong to the Space and stay.
    pub fn restart(
        &mut self,
        bounds: Rect,
        scale: f32,
        profile: Option<Profile<'_>>,
        cx: &mut App,
    ) {
        self.close(cx);
        *self = Self::at_size(
            self.original.clone(),
            self.engines,
            self.leader(),
            bounds,
            scale,
            self.page_size,
            profile,
        )
        .expect("preserve a valid engine selection");
    }

    /// Replace a dead page only. It joins the leading pane where that is a
    /// plain address, and the starting address otherwise. Never repeat a
    /// form. Keep the other pages, drafts, zoom and size.
    pub fn retry_failed(&mut self, index: usize, profile: Option<Profile<'_>>, cx: &mut App) {
        if self.inspecting()
            || self.pressed.is_some()
            || !self.panes.get(index).is_some_and(|p| p.failed)
        {
            return;
        }
        // The new page knows nothing of what was clicked before.
        self.set_mode(Mode::Follow);
        self.sample_armed = false;
        self.capture_failed = false;
        if self.pointer == Some(index) {
            self.pointer = None;
        }
        let address = self
            .follow
            .joining()
            .filter(|_| index != self.leader() && !self.engines.guide())
            .or_else(|| self.opens(index).then(|| self.original.clone()));
        let commands = self.replay.invalidate(index, Reason::Page);
        self.apply(commands);
        self.panes[index].close(cx);
        self.replace(index, address.as_deref(), profile);
        // Only this pane's failure held up the others.
        if self
            .stopped()
            .is_some_and(|stop| stop.pane == index && stop.reason == Reason::Interrupted)
        {
            self.link(self.leader());
        }
    }

    /// The starting address may work only once. Then it is for the leading
    /// pane, and the others open the next ordinary page.
    fn opens(&self, pane: usize) -> bool {
        pane == self.leader() || opens_elsewhere(&self.original)
    }

    /// Open a new page in this pane, or none yet.
    fn replace(&mut self, index: usize, url: Option<&str>, profile: Option<Profile<'_>>) {
        self.follow.reset(index);
        if url.is_none() {
            self.follow.hold(index);
        }
        let cell = self.page_size.cell(self.area, index, self.panes.len());
        let pane = &mut self.panes[index];
        *pane = Pane::new(
            pane.engine,
            url,
            cell,
            self.scale,
            self.engines.guide(),
            self.page_size,
            profile,
        );
        if self.zoom != 100 {
            pane.zoom(self.zoom);
        }
    }

    /// A pane without a page is about to get one.
    pub fn opening(&self) -> bool {
        !self.opening.is_empty()
    }

    pub fn open_waiting(&mut self, mut profile: Option<Profile<'_>>) {
        for (pane, url) in std::mem::take(&mut self.opening) {
            self.replace(pane, Some(&url), profile.as_mut().map(Profile::reborrow));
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
            .filter(|_| self.panes[self.leader()].presented())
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
    /// Every pane shows the page that the leading pane shows.
    pub fn can_link(&self) -> bool {
        self.panes.iter().all(Pane::ready)
            && (0..self.panes.len()).all(|i| self.follow.course(i) == Course::Same)
    }

    /// Another pane can take over at any moment between two gestures. The
    /// others keep their pages and follow from its next step on.
    pub fn can_lead(&self, pane: usize) -> bool {
        !self.inspecting()
            && self.pressed.is_none()
            && self.panes.get(pane).is_some_and(Pane::presented)
    }

    pub fn standing(&self, pane: usize) -> Standing {
        let view = &self.panes[pane];
        if view.failed {
            return Standing::Stopped;
        }
        if pane == self.leader() {
            return Standing::Leading;
        }
        if self.follow.course(pane) == Course::Held {
            return Standing::Held;
        }
        if !view.presented() {
            return Standing::Waiting;
        }
        match self.follow.course(pane) {
            Course::Elsewhere => Standing::Elsewhere,
            Course::Held => Standing::Held,
            Course::Underway => Standing::Waiting,
            Course::Same => match self.replay.link(pane) {
                Link::Diverged(_) => Standing::Missed,
                Link::LeftOut(reason) => Standing::LeftOut(reason),
                Link::Waiting => Standing::Waiting,
                Link::Linked if view.loading => Standing::Waiting,
                Link::Linked => Standing::Following,
            },
        }
    }

    pub fn mode(&self) -> Mode {
        self.replay.mode()
    }

    pub fn mirrors(&self) -> bool {
        self.linked() && self.mode() == Mode::Mirror
    }

    /// The user already agreed to it in this comparison.
    pub fn agreed(&self) -> bool {
        self.agreed
    }

    /// Link the panes this way from now on. Choosing the same mode again
    /// takes back the panes that were left out.
    pub fn choose_mode(&mut self, mode: Mode) {
        if self.inspecting() || !self.linked() && !self.can_lead(self.leader()) {
            return;
        }
        if !self.linked() {
            self.link(self.leader());
        }
        self.agreed |= mode == Mode::Mirror;
        self.set_mode(mode);
    }

    fn set_mode(&mut self, mode: Mode) {
        self.sample_armed = false;
        let commands = self.replay.set_mode(mode);
        self.apply(commands);
        self.follow.set_mode(mode);
    }

    /// An engine here can't check fields, so nobody else gets what is typed.
    pub fn keeps_keys(&self) -> bool {
        self.replay.keeps_keys()
    }

    /// What just happened stayed in the leading pane.
    pub fn kept_private(&self) -> bool {
        self.linked() && self.replay.kept_private()
    }

    /// A page asked for something a comparison doesn't offer, such as a
    /// file or a permission.
    pub fn refused(&self) -> Option<usize> {
        self.refused
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(6))
            .map(|(pane, _)| pane)
    }

    pub fn return_step(&self) -> Option<ReturnStep> {
        if self.inspecting()
            || self.pressed.is_some()
            || self.engines.guide()
            || !self.panes.iter().any(Pane::presented)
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

    /// Reissue only the starting GET, never a form, the current leader's
    /// address or a redirect from one of the panes.
    pub fn return_to_start(&mut self, step: ReturnStep) {
        if self.return_step() != Some(step) {
            return;
        }
        self.pointer = None;
        self.char_key = None;
        for i in 0..self.panes.len() {
            if !self.opens(i) {
                self.follow.hold(i);
                continue;
            }
            let commands = self.replay.invalidate(i, Reason::Page);
            self.apply(commands);
            self.follow.reset(i);
            let pane = &mut self.panes[i];
            pane.port.reset();
            pane.text_focus.reset();
            pane.loading = true;
            pane.web(Web::Load(self.original.clone()));
        }
    }

    pub fn interactive(&self, pane: usize) -> bool {
        if self.inspecting() {
            return false;
        }
        if self.linked() {
            pane == self.leader() && self.panes[pane].presented()
        } else {
            !self.waiting() && self.panes[pane].presented()
        }
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn apply(&mut self, commands: Vec<Instruction>) {
        for Instruction {
            pane,
            command,
            answer,
            ..
        } in commands
        {
            let Command::Deliver(Gesture {
                action: Action::Typed(typed),
                ..
            }) = command
            else {
                self.panes[pane].send(command, answer);
                continue;
            };
            let Some(stroke) = self.strokes.get(&typed.ticket) else {
                continue;
            };
            let action = if pane == self.replay.leader() {
                Some(&stroke.lead)
            } else {
                stroke.others.as_ref()
            };
            let Some(action) = action.cloned() else {
                continue;
            };
            let steps = vec![Step::Act(Web::Focus(true)), Step::Act(action)];
            match answer {
                Some(answer) => self.panes[pane].bound(answer, steps),
                None => {
                    for step in steps {
                        if let Step::Act(action) = step {
                            self.panes[pane].web(action);
                        }
                    }
                }
            }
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
        self.follow.set_mode(self.replay.mode());
    }
    pub fn choose_leader(&mut self, pane: usize, was_linked: bool) {
        // The last painted row can still receive a click after a mismatch.
        if self.linked() == was_linked {
            self.resume(pane);
        }
    }

    pub fn resume(&mut self, leader: usize) {
        if self.can_lead(leader) {
            self.link(leader);
        }
    }

    fn link(&mut self, leader: usize) {
        self.pause(self.leader(), Reason::Paused);
        if self.replay.resume(leader) {
            self.follow.lead(leader);
            self.focus = leader;
            self.char_key = None;
            let now = Instant::now();
            self.realign.clear();
            for (i, pane) in self.panes.iter_mut().enumerate() {
                pane.text_focus.reset();
                pane.web(Web::Focus(true));
                if i != leader {
                    self.realign.push((i, now));
                }
            }
        }
    }

    fn invalidate(&mut self, pane: usize, reason: Reason) {
        self.gathering = None;
        self.capture_failed = false;
        self.sample_armed = false;
        if !self.linked()
            && let Some(pressed) = self.pressed.take()
        {
            self.panes[pressed].send(Command::Cancel, None);
        }
        let commands = self.replay.invalidate(pane, reason);
        self.apply(commands);
        if pane == self.leader() && reason == Reason::Layout {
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

    /// A comparison has no tabs. Each pane opens its own copy of a link that
    /// asked for a new one. The address of a form would repeat a submission
    /// without what was in it.
    fn open(&mut self, pane: usize, url: String, background: bool) {
        let link = if self.linked() {
            self.replay.followed_link(pane)
        } else {
            pane == self.focus
        };
        if link && !background {
            self.panes[pane].web(Web::Load(url));
        } else if !background {
            self.refused = Some((pane, Instant::now()));
        }
    }

    pub fn poll(&mut self, cx: &mut App) -> bool {
        let before = self.stopped();
        let standing = |scene: &Self| {
            (0..scene.panes.len())
                .map(|i| scene.standing(i))
                .collect::<Vec<_>>()
        };
        let stood = standing(self);
        let clock = self.now();
        let mut events = Vec::new();
        let mut changed = false;
        for (i, pane) in self.panes.iter_mut().enumerate() {
            changed |= pane.poll(&mut events, i, cx);
        }
        let mut answers = Vec::new();
        let mut dropped = Vec::new();
        // Drain navigation events from every pane before committing any
        // pending gesture. IPC arrival order is unrelated.
        for (i, event) in events {
            match event {
                Event::Compared(reply) => {
                    if self.panes[i].measurement.accept(&reply) {
                        changed = true;
                    } else {
                        answers.push((i, reply));
                    }
                    continue;
                }
                Event::Address {
                    url,
                    share,
                    same_document,
                } => {
                    self.follow.address(clock, i, &url, share, same_document);
                    if !same_document {
                        self.invalidate(i, Reason::Page);
                    }
                    let pane = &mut self.panes[i];
                    pane.entry = pane.entry.wrapping_add(1);
                    if !same_document {
                        pane.port.reset();
                        pane.edited = false;
                        pane.failed = false;
                        pane.measurement = Measurement::new(Instant::now());
                        pane.text_focus.reset();
                        // Chromium keeps a zoom level per site in the profile.
                        // Use this comparison's, not the last one's.
                        pane.web(Web::Zoom(self.zoom));
                        self.realign.retain(|(lane, _)| *lane != i);
                        pane.apart = true;
                    }
                    pane.url = url;
                    pane.shared = share;
                    self.edited = self.panes.iter().any(|pane| pane.edited);
                }
                Event::Loading {
                    running,
                    back,
                    forward,
                } => {
                    self.panes[i].back = back;
                    self.panes[i].forward = forward;
                    if running {
                        self.gathering = None;
                        self.panes[i].measurement = Measurement::new(Instant::now());
                    }
                    self.panes[i].loading = running;
                    self.follow.loading(i, running);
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
                Event::Selection(text) => self.panes[i].selection = text,
                Event::CompositionBounds { x, y, height } => {
                    self.panes[i].text_focus.place(x, y, height)
                }
                Event::Failure { .. } => {
                    // The browser still runs. Another address can succeed.
                    self.panes[i].failed = true;
                    self.panes[i].loading = false;
                    self.follow.loading(i, false);
                }
                Event::Fullscreen(true) => self.panes[i].web(Web::ExitFullscreen),
                Event::Dropped(answer) => {
                    dropped.push((i, answer));
                    continue;
                }
                Event::Open { url, background } => self.open(i, url, background),
                // An open dialog would hold up the whole page. Nobody has
                // agreed to what it asks.
                Event::Dialog(DialogEvent::Show(dialog)) => {
                    if let Some(host) = &self.panes[i].host {
                        host.answer_dialog(DialogReply::dismiss(dialog.id));
                    }
                    self.refused = Some((i, Instant::now()));
                }
                Event::Refused | Event::Capture(_) | Event::Upload(_) | Event::Download(_) => {
                    self.refused = Some((i, Instant::now()));
                }
                _ => continue,
            }
            changed = true;
        }
        let now = Instant::now();
        for i in 0..self.panes.len() {
            self.place(i);
            let pane = &mut self.panes[i];
            if pane.ready()
                && let Some(query) = pane.measurement.query(now, &mut self.replay)
            {
                pane.web(Web::Compare(query));
            }
        }
        // The user looks at the leading pane. Without it nothing can follow.
        let leader = self.leader();
        if self.panes[leader].failed && self.panes[leader].host.is_none() {
            self.pause(leader, Reason::Interrupted);
        }
        if self.linked() {
            for (i, answer) in dropped {
                let commands = self.replay.dropped(clock, i, answer);
                self.apply(commands);
            }
            for (i, reply) in answers {
                let commands = self.replay.answer(clock, i, reply);
                self.apply(commands);
            }
            for visit in self.follow.tick(clock) {
                self.visit(visit);
            }
            self.rejoin(now);
            let commands = self.replay.tick(clock);
            self.apply(commands);
        }
        // Late answers only ever name recent keys.
        while self.strokes.len() > 1024 {
            self.strokes.pop_first();
        }
        changed |= self.poll_capture(now);
        if self.stopped() != before {
            self.sample_armed = false;
            self.pressed = None;
            self.pointer = None;
            self.char_key = None;
            changed = true;
        }
        changed || standing(self) != stood
    }

    fn visit(&mut self, visit: Visit) {
        let pane = &self.panes[visit.pane];
        if pane.empty() {
            self.opening.push((visit.pane, visit.url));
        } else {
            pane.web(Web::Load(visit.url));
        }
    }

    fn place(&mut self, i: usize) {
        let pane = &self.panes[i];
        self.replay.place(
            i,
            Place {
                origin: self.follow.origin(i),
                address: self.follow.place(i),
                document: self.follow.document(i),
                ready: pane.presented() && !pane.url.is_empty(),
            },
        );
    }

    // A pane that reached the same page again starts at its top. Give the
    // page a moment to lay out, then put it where the leading pane is.
    fn rejoin(&mut self, now: Instant) {
        for i in 0..self.panes.len() {
            if i != self.leader()
                && self.panes[i].apart
                && self.panes[i].ready()
                && self.panes[self.leader()].ready()
                && self.follow.course(i) == Course::Same
            {
                self.panes[i].apart = false;
                self.realign.push((i, now + Duration::from_millis(350)));
            }
        }
        let clock = self.now();
        let due = self
            .realign
            .extract_if(.., |(_, at)| now >= *at)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        for i in due {
            if self.follow.course(i) == Course::Same {
                let commands = self.replay.realign(clock, i);
                self.apply(commands);
            }
        }
    }

    fn gesture(&mut self, pane: usize, at: Point, action: Action) {
        let gesture = Gesture { at, action };
        if self.linked() {
            let now = self.now();
            // Scrolling with a key is no reason to follow a change of address.
            let acts = match action {
                Action::Release => true,
                Action::Typed(typed) => typed.presses || !typed.moves,
                _ => false,
            };
            if acts {
                self.follow.acted(now);
            }
            let commands = self.replay.input(now, pane, gesture);
            if self.replay.consented() {
                self.follow.together(now);
            }
            self.apply(commands);
            if !self.linked() {
                self.pressed = None;
            }
        } else if !self.waiting() {
            self.panes[pane].send(Command::Deliver(gesture), None);
        }
    }

    pub fn navigate_key(&mut self, key: Key) {
        let leader = self.leader();
        if self.linked() && self.interactive(leader) {
            self.gesture(leader, Point::default(), Action::Navigation(key));
        }
    }

    /// A key, text or paste for the page. The leading pane gets it as it is.
    /// The others get it in the same field, unless that field is private.
    pub fn keyboard(&mut self, action: Web) {
        if !self.linked() {
            self.independent(action);
            return;
        }
        let leader = self.leader();
        if !self.interactive(leader) || !action.keyboard_input() && action != Web::CancelComposition
        {
            return;
        }
        let (others, code) = match &action {
            Web::Key { code, down, .. } => (Some(action.clone()), Some((*code, *down))),
            // Other engines would show an unfinished word as final text.
            Web::Compose { .. } | Web::FinishComposition | Web::CancelComposition => (None, None),
            Web::CommitComposition(text) => (Some(Web::Text(text.clone())), None),
            // The clipboard belongs to this window, not to every page.
            Web::Edit(Edit::Copy) => (None, None),
            Web::Edit(Edit::Cut) => (
                Some(Web::Key {
                    code: 46,
                    modifiers: 0,
                    text: String::new(),
                    down: true,
                }),
                None,
            ),
            _ => (Some(action.clone()), None),
        };
        self.ticket = self.ticket.wrapping_add(1);
        let typed = Typed {
            ticket: self.ticket,
            submits: code == Some((13, true)),
            presses: matches!(code, Some((13 | 32, _))),
            down: code.is_none_or(|(_, down)| down),
            text: match &action {
                Web::Key { text, down, .. } => {
                    *down && code != Some((13, true)) && !text.is_empty()
                }
                Web::Text(_) | Web::Paste(_) | Web::CommitComposition(_) => true,
                _ => false,
            },
            // Tab, Escape, Space and everything from Page Up to the arrows.
            moves: matches!(
                &action,
                Web::Key {
                    code: 9 | 27 | 32..=40,
                    modifiers: 0,
                    ..
                }
            ),
            local: others.is_none(),
        };
        self.strokes.insert(
            self.ticket,
            Stroke {
                lead: action,
                others,
            },
        );
        self.gesture(leader, Point::default(), Action::Typed(typed));
    }

    /// The text selected in the pane that has the keyboard.
    pub fn selection(&self) -> &str {
        &self.panes[self.focus].selection
    }

    pub fn text_focus(&self) -> Option<&TextFocus> {
        let pane = &self.panes[self.focus];
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if pane.native.is_some() {
            // The input overlay only supplies checked gestures to AppKit.
            return None;
        }
        (!self.inspecting()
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
        self.char_key = None;
        self.follow.together(self.now());
        // Panes on the same page take the same step. Their histories can
        // differ, so the address that follows still decides.
        let together = self.linked();
        for i in 0..self.panes.len() {
            let pane = &mut self.panes[i];
            let has = if step.forward {
                pane.forward
            } else {
                pane.back
            };
            if i == step.pane || together && has && self.follow.course(i) == Course::Same {
                pane.text_focus.reset();
                pane.web(if step.forward {
                    Web::Forward
                } else {
                    Web::Back
                });
            }
        }
    }

    /// Load the page again, in every pane while they are linked. A page
    /// that came from a form stays as it is.
    pub fn reload(&mut self, fresh: bool) {
        if self.inspecting() || self.waiting() || self.pressed.is_some() {
            return;
        }
        let together = self.linked();
        for i in 0..self.panes.len() {
            if (together || i == self.focus) && self.panes[i].shared && self.panes[i].host.is_some()
            {
                self.panes[i].text_focus.reset();
                self.panes[i].web(Web::Reload { fresh });
            }
        }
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
                // Keep holding at the edge until the button comes up.
                return;
            }
            self.panes[pressed].send(Command::Cancel, None);
            self.pressed = None;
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
        self.mirrors()
            && !self.inspecting()
            && self.pressed.is_none()
            && !self.guide_only()
            && self.panes[self.leader()].presented()
    }
    pub fn choosing_field(&self) -> bool {
        self.sample_armed
    }
    pub fn toggle_sample(&mut self) {
        self.sample_armed = !self.sample_armed && self.sample_available();
    }
    fn sample_at(&mut self, pos: Pos) -> bool {
        let leader = self.leader();
        if !self.sample_available() {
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
            self.sample_at(pos);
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
                let edge = self.panes[i].edge(pos);
                self.gesture(i, edge, Action::Motion);
                self.gesture(i, edge, Action::Release);
            } else {
                self.panes[i].send(Command::Cancel, None);
            }
        }
    }

    /// A wheel turns in notches. A touchpad glides.
    pub fn scroll(&mut self, pane: usize, pos: Pos, dx: i16, dy: i16, wheel: bool) {
        if !self.interactive(pane) {
            return;
        }
        if (dx != 0 || dy != 0)
            && let Some(at) = self.panes[pane].point(pos)
        {
            self.gesture(
                pane,
                at,
                if wheel {
                    Action::Wheel { dx, dy }
                } else {
                    Action::Glide { dx, dy }
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_slow_or_stalled_page_takes_no_input() {
        let bounds = rect(11., 7., 320., 460.);
        let mut pane = Pane::new(
            "Test",
            Some(""),
            bounds,
            1.,
            false,
            PageSize::default(),
            None,
        );
        assert!(pane.failed); // No renderer was found.
        pane.failed = false;
        let start = Instant::now();
        for n in 0..=10 {
            pane.health.need_frame(start + Duration::from_secs(n), true);
        }
        assert!(pane.stalled() && !pane.ready());
        pane.image = image(1, 1, vec![0; 4]);
        pane.awaiting_frame = false;
        pane.loading = false;
        assert!(!pane.ready());
        pane.health
            .need_frame(start + Duration::from_secs(11), false);
        assert!(pane.ready());
        // A page can take input before its last image has loaded.
        pane.loading = true;
        assert!(pane.presented() && !pane.ready());
    }

    #[test]
    fn resize_requires_a_fresh_frame_before_a_hit_can_be_replayed() {
        let bounds = rect(11., 7., 320., 460.);
        let mut pane = Pane::new(
            "Test",
            Some(""),
            bounds,
            1.,
            false,
            PageSize::default(),
            None,
        );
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
            Some(""),
            rect(0., 0., 720., 486.),
            1.5,
            false,
            PageSize::default(),
            None,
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
        answers: Arc<std::sync::Mutex<Vec<NonZeroU32>>>,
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
        fn bound(&self, answer: NonZeroU32, steps: Vec<Step>) {
            self.answers.lock().unwrap().push(answer);
            for step in steps {
                match step {
                    Step::Motion(x, y) => self.inputs.lock().unwrap().push(Input::Motion(x, y)),
                    Step::Scroll(x, y) => self.inputs.lock().unwrap().push(Input::Scroll(x, y)),
                    Step::Wheel(x, y) => self.inputs.lock().unwrap().push(Input::Wheel(x, y)),
                    Step::Act(action) => self.web(action),
                }
            }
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
                    Some("https://example.test/"),
                    page_size.cell(area, i, 2),
                    1.,
                    false,
                    page_size,
                    None,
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
        let mut scene = Comparison {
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
            inspect_soon: None,
            capture_failed: false,
            original: "https://example.test/".into(),
            start: Instant::now(),
            replay: Replay::new(2, 0).unwrap(),
            follow: Follow::new(2, 0),
            agreed: false,
            strokes: BTreeMap::new(),
            ticket: 0,
            refused: None,
            opening: Vec::new(),
            realign: Vec::new(),
            pressed: None,
            pointer: None,
        };
        for pane in 0..2 {
            scene
                .follow
                .address(0, pane, "https://example.test/", true, false);
            scene.place(pane);
        }
        (scene, hosts)
    }

    fn mirrored() -> (Comparison, [RecordedHost; 2]) {
        let (mut scene, hosts) = test_scene(true);
        scene.choose_mode(Mode::Mirror);
        (scene, hosts)
    }

    // What poll() does when a page reports its address.
    fn arrive(scene: &mut Comparison, pane: usize, url: &str, get: bool) {
        let now = scene.now();
        scene.follow.address(now, pane, url, get, false);
        scene.panes[pane].url = url.into();
        scene.panes[pane].shared = get;
        scene.panes[pane].entry += 1;
        scene.place(pane);
    }

    // Every page handles every key at once.
    static BEAT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

    /// A control has to stay where it is before the other panes press it.
    fn look_again(scene: &mut Comparison) {
        std::thread::sleep(Duration::from_millis(60));
        let commands = scene.replay.tick(scene.now());
        scene.apply(commands);
    }

    fn answer(scene: &mut Comparison, pane: usize, host: &RecordedHost) -> Vec<Web> {
        let field = mellow_host::compare::Target {
            flags: mellow_host::compare::Target::ORDINARY,
            ..Default::default()
        };
        answer_as(scene, pane, host, field)
    }

    fn answer_as(
        scene: &mut Comparison,
        pane: usize,
        host: &RecordedHost,
        target: mellow_host::compare::Target,
    ) -> Vec<Web> {
        use mellow_host::compare::{Area, Reply, Sample, Target};
        let (asked, sent): (Vec<_>, Vec<_>) = host
            .take_web()
            .into_iter()
            .partition(|action| matches!(action, Web::Compare(_)));
        for action in asked {
            let Web::Compare(probe) = action else {
                unreachable!()
            };
            let reply = Reply::Hit {
                id: probe.id,
                result: Ok(Sample {
                    at: probe.at,
                    area: Area::WHOLE,
                    target: Target {
                        origin: [1, 2],
                        keys: [[1, 1]; 7],
                        context: Some(Default::default()),
                        ..target
                    },
                    page: [1, pane as u32],
                    beat: BEAT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                }),
            };
            let now = scene.now();
            let commands = scene.replay.answer(now, pane, reply);
            scene.apply(commands);
        }
        sent
    }

    #[test]
    fn returning_loads_the_starting_address_and_never_a_redirect_or_a_form() {
        let (mut scene, hosts) = test_scene(true);
        arrive(&mut scene, 0, "https://example.test/receipt", false);
        arrive(&mut scene, 1, "https://other.test/callback", true);
        let stale = scene.return_step().unwrap();
        scene.panes[1].entry += 1;
        scene.return_to_start(stale);
        assert!(hosts.iter().all(|h| h.take_web().is_empty()));
        let step = scene.return_step().unwrap();
        scene.return_to_start(step);
        for host in &hosts {
            assert!(matches!(host.take_web().as_slice(),
                [Web::Load(url)] if url == "https://example.test/"));
        }
        // Nothing to confirm or link again afterwards.
        assert!(scene.linked());
        scene.pressed = Some(0);
        assert!(scene.return_step().is_none());
    }

    #[test]
    fn an_address_that_may_work_once_opens_in_the_leading_pane_alone() {
        const ONCE: &str = "https://example.test/verify?token=abc";
        let engines = Adapters(Adapters::CHROMIUM | Adapters::GECKO);
        let area = rect(0., 0., 720., 486.);
        // No engine is installed here, so each attempt to open one fails.
        let failed = |url: &str, leader| {
            Comparison::new(url.into(), engines, leader, area, 1., None)
                .unwrap()
                .panes
                .iter()
                .map(|pane| pane.failed)
                .collect::<Vec<_>>()
        };
        assert_eq!(failed("https://example.test/", 1), [true, true]);
        assert_eq!(failed(ONCE, 1), [false, true]);
        assert_eq!(failed("https://example.test/logout", 0), [true, false]);

        let (mut scene, hosts) = test_scene(true);
        scene.original = ONCE.into();
        scene.return_to_start(scene.return_step().unwrap());
        assert!(matches!(hosts[0].take_web().as_slice(), [Web::Load(url)] if url == ONCE));
        assert!(hosts[1].take_web().is_empty());
        assert_eq!(scene.standing(1), Standing::Held);
        // A page that others can open brings them along.
        arrive(&mut scene, 0, "https://example.test/welcome", true);
        for visit in scene.follow.tick(scene.now() + 5000) {
            scene.visit(visit);
        }
        assert!(matches!(hosts[1].take_web().as_slice(),
            [Web::Load(url)] if url == "https://example.test/welcome"));
        // A pane without an engine opens one for it.
        scene.panes[1].host = None;
        scene.visit(Visit {
            pane: 1,
            url: "https://example.test/".into(),
        });
        assert!(scene.opening());
        scene.open_waiting(None);
        assert!(!scene.opening() && scene.panes[1].failed);
    }

    #[test]
    fn back_forward_and_reload_apply_to_every_pane_on_the_same_page() {
        let (mut scene, hosts) = test_scene(true);
        assert!(scene.history(false).is_none());
        for pane in &mut scene.panes {
            pane.back = true;
            pane.edited = true;
        }
        let step = scene.history(false).unwrap();
        assert!(step.edited && scene.history(true).is_none());
        scene.panes[0].entry += 1;
        scene.travel(step);
        assert!(hosts.iter().all(|h| h.take_web().is_empty()));
        scene.travel(scene.history(false).unwrap());
        for host in &hosts {
            assert!(matches!(host.take_web().as_slice(), [Web::Back]));
        }
        assert!(scene.linked());
        // A form result is not sent again. The other pane still reloads.
        arrive(&mut scene, 1, "https://example.test/receipt", false);
        scene.reload(false);
        assert!(matches!(
            hosts[0].take_web().as_slice(),
            [Web::Reload { fresh: false }]
        ));
        assert!(hosts[1].take_web().is_empty());
        // Its own history is for the address that follows, not for a guess.
        scene.travel(scene.history(false).unwrap());
        assert_eq!(hosts[0].take_web().len(), 1);
        assert!(hosts[1].take_web().is_empty());
        // Separate panes move one at a time.
        scene.separate();
        scene.select_pane(1);
        hosts[0].take_web();
        scene.travel(scene.history(false).unwrap());
        assert!(matches!(hosts[1].take_web().as_slice(), [Web::Back]));
        assert!(hosts[0].take_web().is_empty());
    }

    #[test]
    fn a_key_reaches_the_leader_and_then_the_same_field_elsewhere() {
        let (mut scene, hosts) = mirrored();
        let key = Web::Key {
            code: 76,
            modifiers: 0,
            text: "l".into(),
            down: true,
        };
        scene.keyboard(key.clone());
        assert!(answer(&mut scene, 0, &hosts[0]).is_empty());
        assert_eq!(
            answer(&mut scene, 0, &hosts[0]),
            [Web::Focus(true), key.clone()]
        );
        assert!(answer(&mut scene, 1, &hosts[1]).is_empty());
        assert_eq!(answer(&mut scene, 1, &hosts[1]), [Web::Focus(true), key]);
        // A composition is shown in one pane. The others get the result.
        scene.keyboard(Web::Compose {
            text: "に".into(),
            start: 1,
            end: 1,
            initial: true,
        });
        assert_eq!(hosts[0].take_web().len(), 2);
        assert!(hosts[1].take_web().is_empty());
        scene.keyboard(Web::CommitComposition("日".into()));
        answer(&mut scene, 0, &hosts[0]);
        assert_eq!(
            answer(&mut scene, 0, &hosts[0])[1],
            Web::CommitComposition("日".into())
        );
        answer(&mut scene, 1, &hosts[1]);
        assert_eq!(answer(&mut scene, 1, &hosts[1])[1], Web::Text("日".into()));
        // Copying leaves the other pages and the clipboard alone.
        scene.keyboard(Web::Edit(Edit::Copy));
        assert_eq!(hosts[0].take_web()[1], Web::Edit(Edit::Copy));
        assert!(hosts[1].take_web().is_empty());
    }

    #[test]
    fn clicks_and_keys_stay_in_front_until_the_user_wants_them_everywhere() {
        let (mut scene, hosts) = test_scene(true);
        assert!(scene.linked() && !scene.mirrors() && !scene.agreed());
        assert!(!scene.sample_available());
        let center = scene.panes[0].bounds.center();
        let act = |scene: &mut Comparison| {
            scene.press(0, center);
            scene.release(center);
            scene.keyboard(Web::Text("x".into()));
            scene.keyboard(Web::Paste("y".into()));
            let mut sent = [Vec::new(), Vec::new()];
            for _ in 0..8 {
                for pane in 0..2 {
                    sent[pane].extend(answer(scene, pane, &hosts[pane]));
                }
                look_again(scene);
            }
            sent
        };
        let [lead, other] = act(&mut scene);
        // Down, up and two times focus with a text.
        assert_eq!(lead.len(), 6);
        assert!(other.is_empty(), "{other:?}");
        assert!(hosts[1].answers.lock().unwrap().is_empty());
        scene.choose_mode(Mode::Mirror);
        assert!(scene.mirrors() && scene.agreed());
        let [_, other] = act(&mut scene);
        assert_eq!(other.len(), 6);
        // Using them separately goes back to following.
        scene.separate();
        scene.resume(0);
        assert!(scene.linked() && !scene.mirrors());
        for host in &hosts {
            host.take_web();
        }
        assert!(act(&mut scene)[1].is_empty());
    }

    #[test]
    fn a_link_in_front_takes_the_others_to_its_address() {
        let (mut scene, hosts) = test_scene(true);
        let center = scene.panes[0].bounds.center();
        scene.press(0, center);
        scene.release(center);
        for _ in 0..3 {
            answer(&mut scene, 0, &hosts[0]);
        }
        arrive(&mut scene, 0, "https://example.test/?q=cats", true);
        assert_eq!(scene.standing(1), Standing::Waiting);
        let visits = scene.follow.tick(scene.now() + 200);
        assert_eq!(visits.len(), 1);
        assert_eq!(
            (visits[0].pane, visits[0].url.as_str()),
            (1, "https://example.test/?q=cats")
        );
    }

    #[test]
    fn a_page_without_a_current_frame_takes_no_input() {
        let (mut scene, hosts) = test_scene(false);
        let center = scene.panes[0].bounds.center();
        scene.press(0, center);
        scene.scroll(0, center, 0, 120, true);
        scene.keyboard(Web::Text("x".into()));
        assert!(scene.linked() && scene.replay.settled());
        // After a zoom the old frame shows controls in the wrong place.
        let (mut ready, hosts2) = test_scene(true);
        ready.set_zoom(125);
        for host in &hosts2 {
            host.take_web();
        }
        ready.press(0, center);
        assert!(ready.linked() && ready.replay.settled());
        for host in hosts.iter().chain(&hosts2) {
            assert!(host.take_web().is_empty() && host.take_inputs().is_empty());
        }
    }

    #[test]
    fn a_stopped_follower_never_holds_up_the_others() {
        let (mut scene, hosts) = mirrored();
        scene.panes[1].failed = true;
        scene.place(1);
        let center = scene.panes[0].bounds.center();
        scene.press(0, center);
        answer(&mut scene, 0, &hosts[0]);
        scene.release(center);
        assert_eq!(answer(&mut scene, 0, &hosts[0]).len(), 2);
        assert!(hosts[1].take_web().is_empty() && hosts[1].take_inputs().is_empty());
        assert!(scene.linked());
        assert_eq!(scene.standing(1), Standing::Stopped);
    }

    #[test]
    fn any_shown_pane_can_take_over_between_two_gestures() {
        let (mut scene, _) = test_scene(true);
        arrive(&mut scene, 1, "https://example.test/consent", true);
        assert_eq!(scene.standing(1), Standing::Elsewhere);
        let center = scene.panes[0].bounds.center();
        scene.press(0, center);
        scene.resume(1);
        assert_eq!(scene.leader(), 0);
        scene.release(center);
        scene.resume(1);
        assert_eq!((scene.leader(), scene.linked()), (1, true));
        // Nobody is moved by the choice itself.
        assert!(scene.follow.tick(60_000).is_empty());
        // A click painted before a pause doesn't link the panes again.
        scene.pause(1, Reason::Sensitive);
        scene.choose_leader(0, true);
        assert_eq!(scene.stopped().unwrap().reason, Reason::Sensitive);
        scene.choose_leader(0, false);
        assert!(scene.linked() && scene.leader() == 0);
    }

    #[test]
    fn each_pane_opens_its_own_new_window_and_only_after_a_link() {
        use mellow_host::compare::Target;
        let address = |pane| format!("https://example.test/next?pane={pane}");
        for (flags, opens) in [(0, true), (Target::ACTS, false)] {
            let (mut scene, hosts) = mirrored();
            let target = Target {
                flags,
                ..Target::default()
            };
            // Without a click there is nothing to open.
            scene.open(0, address(0), false);
            assert_eq!(scene.refused(), Some(0));
            scene.refused = None;
            let center = scene.panes[0].bounds.center();
            scene.press(0, center);
            scene.release(center);
            for (pane, host) in hosts.iter().enumerate() {
                for _ in 0..3 {
                    answer_as(&mut scene, pane, host, target.clone());
                    look_again(&mut scene);
                }
                scene.open(pane, address(pane), false);
                let web = host.take_web();
                if opens {
                    assert_eq!(web, [Web::Load(address(pane))]);
                    assert_eq!(scene.refused(), None);
                    // A page can ask again later. Nobody clicked for that.
                    scene.open(pane, address(pane), false);
                }
                assert_eq!(scene.refused.take().map(|(pane, _)| pane), Some(pane));
                assert!(!host.take_web().iter().any(|w| matches!(w, Web::Load(_))));
            }
        }
    }

    #[test]
    fn a_button_released_outside_the_pane_comes_up_at_its_edge() {
        let (mut scene, hosts) = test_scene(true);
        let center = scene.panes[0].bounds.center();
        scene.press(0, center);
        answer(&mut scene, 0, &hosts[0]);
        let outside = gpui::point(scene.panes[0].bounds.right() + gpui::px(90.), center.y);
        scene.motion(outside);
        assert_eq!(scene.pressed, Some(0));
        scene.release(outside);
        assert!(scene.pressed.is_none() && scene.linked());
        assert!(matches!(
            hosts[0].take_web().last(),
            Some(Web::Click { down: false, .. })
        ));
    }
}
