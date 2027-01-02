use crate::{
    browser::{Browser, Frozen, Rejected, State, Window},
    compare, forms, input, pixels, point,
    rules::{Key, Space},
};
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, Edit, Frame, Input, MAX_TEXT, Packet, ProfileReply, Size, ViewId, WebAction as W,
    WebEvent as E,
    forms::{Capabilities, Command, Event, Reason},
    web_url,
};
use serde_json::json;
use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

pub fn send(id: Option<ViewId>, packet: Packet) -> Result<()> {
    write(&mut io::stdout().lock(), id, packet).map(drop)
}

fn write(out: &mut impl io::Write, id: Option<ViewId>, packet: Packet) -> Result<Packet> {
    // A comparison snapshot or a page script cannot attest a sign-in
    // target. Reject even well-formed reports before writing a route ID.
    ensure!(!matches!(
        packet,
        Packet::Forms(_) | Packet::Event(E::SignInField(_))
    ));
    match id {
        Some(id) => {
            let reply = ProfileReply {
                id,
                packet: Some(packet),
            };
            reply.write(out)?;
            Ok(reply.packet.unwrap())
        }
        None => {
            packet.write(out)?;
            Ok(packet)
        }
    }
}

/// The private replies of one regular tab. A page script or a comparison
/// snapshot attests nothing, so a form, a prepared target or a finished
/// write leaves only for a runtime that vouches for it itself (`native`),
/// and only for the top document. Nothing that holds a field value leaves,
/// and no offer to save one.
fn private(out: &mut impl io::Write, id: ViewId, event: Event, native: bool) -> Result<()> {
    ensure!(event.valid());
    let allowed = match &event {
        Event::Capabilities(caps) => {
            *caps
                == Capabilities {
                    fill: native,
                    ..Capabilities::default()
                }
        }
        Event::Refused { .. } => true,
        Event::Forms {
            document, overflow, ..
        } => native && !overflow && document.top_level(),
        Event::Prepared { target, .. } => native && target.document.top_level(),
        Event::Filled { .. } => native,
        Event::Field(_) | Event::Submitted { .. } | Event::Values { .. } => false,
    };
    ensure!(allowed);
    ProfileReply {
        id,
        packet: Some(Packet::Forms(event)),
    }
    .write(out)
}

/// What a sign-in request sees of the browser: one window, and whether
/// this view may use the bound write at all.
struct Pane<'a> {
    window: Window<'a>,
    native: bool,
}

impl forms::Runtime for Pane<'_> {
    fn native(&self) -> bool {
        self.native
    }

    fn sign_in(&mut self) -> Result<Option<forms::Seen>> {
        self.window.sign_in()
    }

    fn fill(&mut self, seen: &forms::Seen, values: &[&[u8]]) -> Result<Result<(), Reason>> {
        self.window.fill(seen, values)
    }
}

/// Report a page that may not load, and that its view is gone.
pub fn refuse(id: Option<ViewId>, url: String) -> Result<()> {
    let code = mellow_surface::RULES_UNUSABLE;
    send(id, Packet::Event(E::Failure { url, code }))?;
    id.map_or(Ok(()), gone)
}

pub fn gone(id: ViewId) -> Result<()> {
    ProfileReply { id, packet: None }.write(&mut io::stdout().lock())
}

const INTERVAL: Duration = Duration::from_millis(16);
const STUCK: Duration = Duration::from_millis(1500);
const WAITING: usize = 512;
/// A page that is busy for this long gets nothing more to wait for. What
/// comes for it waits here instead, and every other tab goes on.
const BEHIND: Duration = Duration::from_millis(400);
/// A page can be busy for a long time and then go on, as in Ladybird's own
/// window. Only a picture that is still not there after this ends the page.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// How long a picture waits for documents inside the page to finish loading.
/// Of 100 loads of a page that embeds 40 documents in a second, 21 ended in
/// Ladybird's assertion without a wait, 10 with 600 ms and 2 with 5 s.
const HOLD: Duration = Duration::from_millis(1500);

/// How long until the next picture. Every picture makes Ladybird lay the
/// page out and paint it again, so a page that shows the same as before is
/// asked less and less often. Anything that happens to it starts over.
fn rest(active: bool, same: u32) -> Duration {
    Duration::from_millis(match (active, same) {
        (true, _) => 35,
        (false, 0..=2) => 220,
        (false, 3..=5) => 440,
        (false, _) => 1000,
    })
}

pub struct View {
    pub context: String,
    pub space: Key,
    id: Option<ViewId>,
    /// A pane of a linked comparison. Other tabs are never asked about
    /// their controls.
    linked: bool,
    questions: compare::Questions,
    input: input::Input,
    size: Size,
    css: Size,
    zoom: u16,
    state: State,
    selection: String,
    find: crate::find::Find,
    hover: String,
    cursor: mellow_surface::Pointer,
    pressed: Option<point::Press>,
    destination: String,
    frozen: bool,
    /// Whether the shell last said that its window shows and focuses this
    /// view. Ladybird itself hears only of the gain.
    focused: bool,
    sign_in: forms::SignIn,
    last: Option<Vec<u8>>,
    /// A frame that the page is still working on.
    capture: Option<pixels::Capture>,
    /// How long a frame usually takes.
    usual: Duration,
    /// How many frames in a row showed nothing new.
    same: u32,
    /// Since when a frame waits for documents inside the page.
    held: Option<Instant>,
    /// A question about what is under the pointer, and the page it is for.
    pointing: Option<(u64, u64)>,
    /// The pointer moved since that question.
    moved: bool,
    /// What came for the page while it didn't answer.
    waiting: VecDeque<Control>,
    pub next: Instant,
    check_dialog: Instant,
    active: Instant,
    interacting: Instant,
}

impl View {
    pub fn open(
        browser: &mut Browser,
        id: Option<ViewId>,
        size: Size,
        url: String,
        space: Space,
        linked: bool,
    ) -> Result<Self> {
        ensure!(web_url(&url));
        let generation = browser.generation(space.key).context("space")?;
        // The first window stays blank. Ladybird opens others only from there.
        let context = browser.new_tab()?;
        browser.join(&context, space);
        let mut view = Self {
            context,
            space: space.key,
            id,
            linked,
            questions: compare::Questions::default(),
            input: input::Input::default(),
            size,
            css: size,
            zoom: 100,
            state: State::default(),
            selection: String::new(),
            find: crate::find::Find::default(),
            hover: String::new(),
            cursor: mellow_surface::Pointer::Default,
            pressed: None,
            destination: url.clone(),
            frozen: false,
            focused: false,
            sign_in: forms::SignIn::default(),
            last: None,
            capture: None,
            usual: Duration::ZERO,
            same: 0,
            held: None,
            pointing: None,
            moved: false,
            waiting: VecDeque::new(),
            next: Instant::now(),
            check_dialog: Instant::now(),
            active: Instant::now() + Duration::from_secs(2),
            interacting: Instant::now(),
        };
        view.input.glides = view.glides();
        view.event(E::Version("2026.53.0".into()))?;
        // The shell sends a sign-in command only to a view that said this
        // first. A stock runtime and a linked pane stay silent.
        if view.pane(browser).native {
            let fill = Capabilities {
                fill: true,
                ..Capabilities::default()
            };
            view.reply(browser, [Event::Capabilities(fill)])?;
        }
        view.event(E::RulesApplied(generation))?;
        view.resize(browser, size, 100)?;
        view.navigate(browser, W::Load(url))?;
        Ok(view)
    }

    pub fn refuse(&self) -> Result<()> {
        refuse(self.id, self.destination.clone())
    }

    pub fn event(&self, event: E) -> Result<()> {
        send(self.id, Packet::Event(event))
    }

    fn resize(&mut self, browser: &mut Browser, size: Size, zoom: u16) -> Result<()> {
        // A pending screenshot can be clipped to the new viewport. Discard
        // all its strips before changing the bounds used by the renderer.
        self.leave(browser);
        let mut window = browser.window(&self.context);
        self.pressed = None;
        self.input.release(&mut window)?;
        let css = Size::new(
            (size.width() * 100).div_ceil(zoom.into()),
            (size.height() * 100).div_ceil(zoom.into()),
        );
        window.command(
            "browsingContext.setViewport",
            json!({
                "viewport":{"width":css.width(),"height":css.height()},
                "devicePixelRatio":1
            }),
        )?;
        self.zoom = zoom;
        self.size = size;
        self.css = css;
        self.last = None;
        Ok(())
    }

    fn loading(&self, running: bool) -> Result<()> {
        self.event(E::Loading {
            running,
            back: self.state.back,
            forward: self.state.forward,
        })
    }

    fn navigate(&mut self, browser: &mut Browser, action: W) -> Result<()> {
        self.pressed = None;
        if let W::Load(url) | W::OpenStopped(url) = &action {
            let allow = matches!(action, W::OpenStopped(_));
            browser.visit(&self.context, url, allow)?;
        }
        let mut window = browser.window(&self.context);
        self.input.release(&mut window)?;
        self.loading(true)?;
        self.state.loading = true;
        self.state.failed = false;
        match action {
            W::Load(url) | W::OpenStopped(url) => {
                ensure!(web_url(&url));
                self.destination.clone_from(&url);
                window.load(&url)?;
            }
            W::Back | W::Forward => {
                let delta = if matches!(action, W::Back) { -1 } else { 1 };
                window.command("browsingContext.traverseHistory", json!({"delta":delta}))?;
            }
            W::Reload { fresh: false } => window.refresh()?,
            W::Reload { fresh: true } => {
                window.command(
                    "browsingContext.reload",
                    json!({"ignoreCache":true,"wait":"none"}),
                )?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn update(&mut self, state: State) -> Result<()> {
        if self.state.stops != state.stops {
            self.state.stops = state.stops;
            self.event(E::Stopped {
                url: state.stopped.clone(),
            })?;
            (self.state.back, self.state.forward) = (state.back, state.forward);
            self.loading(false)?;
            self.state.failed = true;
        }
        if state.refused {
            return Ok(());
        }
        if state.failed || (!web_url(&state.url) && state.url != "about:blank") {
            if !self.state.failed {
                self.event(E::Failure {
                    url: self.destination.clone(),
                    code: -1,
                })?;
                self.loading(false)?;
            }
            self.state.failed = true;
            return Ok(());
        }
        if !web_url(&state.url) {
            return Ok(());
        }
        // A reload commits a new document with the same session history ID.
        let committed = self.state.committed != state.committed;
        let changed = committed
            || self.state.url != state.url
            || self.state.document != state.document
            || self.state.failed
            || self.state.share != state.share;
        if changed {
            let same_document =
                !committed && !state.document.is_empty() && state.document == self.state.document;
            self.event(E::Address {
                url: state.url.clone(),
                share: state.share,
                same_document,
            })?;
            self.destination.clone_from(&state.url);
            self.sign_in.interrupt();
            self.selection.clear();
            self.pressed = None;
            self.hover.clear();
            self.cursor = mellow_surface::Pointer::Default;
            self.last = None;
            self.same = 0;
        }
        if (changed || self.state.title != state.title) && !state.title.is_empty() {
            self.event(E::Title {
                url: state.url.clone(),
                title: state.title.clone(),
            })?;
        }
        let changed = changed
            || (self.state.loading, self.state.back, self.state.forward)
                != (state.loading, state.back, state.forward);
        self.state = state;
        if changed {
            self.loading(self.state.loading)?;
        }
        Ok(())
    }

    /// Whether there is something to do before [`View::next`].
    pub fn ready(&self, browser: &Browser) -> bool {
        self.capture.as_ref().is_some_and(|c| c.ready(browser))
    }

    /// Other pages don't wait for this one.
    fn stuck(&self) -> bool {
        self.capture.as_ref().is_some_and(|c| c.age() > STUCK)
    }

    /// The page has had something for a while and didn't answer. Input
    /// for it waits, so that it can't hold up another tab.
    fn behind(&self) -> bool {
        let limit = BEHIND.max(self.usual * 3);
        self.capture.as_ref().is_some_and(|c| c.age() > limit)
            || self.input.unanswered().is_some_and(|age| age > limit)
    }

    /// A regular tab. A pane of a linked comparison needs every answer in
    /// order before the next pane gets its step.
    fn glides(&self) -> bool {
        self.id.is_some() && !self.linked
    }

    pub fn leave(&mut self, browser: &mut Browser) {
        if let Some(capture) = self.capture.take() {
            capture.forget(browser);
        }
    }

    /// Whether it is time for [`View::paint`]. Anything Ladybird reports
    /// about the page can change what it shows.
    pub fn due(&mut self, browser: &mut Browser) -> bool {
        let now = Instant::now();
        if browser.stirred(&self.context) && self.same != 0 {
            self.same = 0;
            self.next = self.next.min(now + rest(false, 0));
        }
        self.next <= now || self.ready(browser)
    }

    /// Take the answer about what is under the pointer, and ask again if
    /// the pointer moved meanwhile. At most one question is with the page.
    pub fn point(&mut self, browser: &mut Browser) -> Result<()> {
        if let Some((question, stamp)) = self.pointing
            && browser.arrived(question)
        {
            self.pointing = None;
            let answer = browser.result(question).context("pointer")?;
            let hit = point::Hit::parse(answer.and_then(crate::browser::evaluated))?;
            if stamp == self.state.stamp && !self.frozen {
                if hit.link != self.hover {
                    self.hover = hit.link;
                    self.event(E::Hover(self.hover.clone()))?;
                }
                if hit.cursor != self.cursor {
                    self.cursor = hit.cursor;
                    self.event(E::Cursor(self.cursor))?;
                }
            }
        }
        if self.moved && self.pointing.is_none() {
            self.moved = false;
            let question = point::Hit::question(self.input.heading());
            let question = browser.window(&self.context).keep_evaluation(&question)?;
            self.pointing = Some((question, self.state.stamp));
        }
        Ok(())
    }

    /// Nothing is under a pointer that left.
    fn unpoint(&mut self, browser: &mut Browser) {
        self.moved = false;
        if let Some((question, _)) = self.pointing.take() {
            browser.forget(question);
        }
    }

    /// Go on with what came while the page didn't answer.
    fn resume(&mut self, browser: &mut Browser) -> Result<()> {
        for control in std::mem::take(&mut self.waiting) {
            self.control(browser, control)?;
        }
        Ok(())
    }

    pub fn paint(&mut self, browser: &mut Browser) -> Result<()> {
        let now = Instant::now();
        if let Some(capture) = self.capture.take() {
            if !capture.ready(browser) {
                let age = capture.age();
                self.capture = Some(capture);
                self.next = now + Duration::from_millis(50);
                ensure!(age < PATIENCE, Frozen);
                // A script dialog can be what the page waits for.
                if now >= self.check_dialog {
                    self.check_dialog = now + crate::browser::CHECK_DIALOG;
                    browser.dismiss_dialog(&self.context)?;
                    // Ladybird never answers for a page that crashed.
                    let state = browser.window(&self.context).history()?;
                    if state.failed {
                        self.leave(browser);
                        self.update(state)?;
                    }
                }
                return Ok(());
            }
            let took = capture.age();
            self.usual = match self.usual.is_zero() {
                true => took,
                false => (self.usual * 3 + took) / 4,
            };
            // Start the next paint before decoding this one, but only
            // after every strip arrived. Never build up a queue of frames.
            if now < self.interacting {
                self.next = now + INTERVAL.saturating_sub(took);
                if self.next <= now
                    && now < self.check_dialog
                    && !self.frozen
                    && !self.state.loading
                    && self.waiting.is_empty()
                    && let Err(error) = self.paint_ahead(browser)
                {
                    capture.forget(browser);
                    return Err(error);
                }
            }
            let frame = capture.finish(browser);
            self.show(browser, frame)?;
            return self.resume(browser);
        }
        self.next = now + rest(now < self.active, self.same);
        self.input.advance(&mut browser.window(&self.context))?;
        if !self.waiting.is_empty() && !self.behind() {
            self.resume(browser)?;
        }
        if self.frozen {
            return Ok(());
        }
        // Headless Ladybird otherwise waits indefinitely for an invisible
        // JavaScript dialog. This does not touch the site's HTML overlays.
        if now >= self.check_dialog {
            self.check_dialog = now + crate::browser::CHECK_DIALOG;
            browser.dismiss_dialog(&self.context)?;
        }
        let state = browser.window(&self.context).history()?;
        if browser.take_dismissal(&self.context) {
            self.event(E::Refused)?;
        }
        let valid = !state.failed && !state.refused && web_url(&state.url);
        self.update(state)?;
        if !valid {
            return Ok(());
        }
        if self.state.loading {
            self.same = 0;
        }
        // Ladybird 2026.53.0 can end a page that is asked for a picture just
        // when a document inside it arrives. Wait until they are all there,
        // but not for long: a page can keep loading them.
        if browser.embedding(&self.context) {
            let since = *self.held.get_or_insert(now);
            if now.duration_since(since) < HOLD {
                self.next = now + Duration::from_millis(20);
                return Ok(());
            }
        }
        self.held = None;
        let mut window = browser.window(&self.context);
        self.capture = Some(pixels::capture(&mut window, self.css, self.size)?);
        Ok(())
    }

    fn still_showing(&self, after: &State) -> bool {
        !self.frozen
            && !after.failed
            && !after.refused
            && after.document == self.state.document
            && after.url == self.state.url
            && after.stamp == self.state.stamp
    }

    fn paint_ahead(&mut self, browser: &mut Browser) -> Result<()> {
        let state = browser.window(&self.context).history()?;
        if state.loading || !self.still_showing(&state) || browser.embedding(&self.context) {
            return Ok(());
        }
        let mut window = browser.window(&self.context);
        self.input.advance(&mut window)?;
        self.capture = Some(pixels::capture(&mut window, self.css, self.size)?);
        self.next = Instant::now() + INTERVAL;
        Ok(())
    }

    fn show(&mut self, browser: &mut Browser, frame: Result<Frame>) -> Result<()> {
        let frame = frame?;
        let after = browser.window(&self.context).history()?;
        // A navigation between two strips must not display an old URL over
        // new content. Recheck the UI process, including same-URL reloads.
        if !self.still_showing(&after) {
            self.leave(browser);
            return Ok(());
        }
        if self.last.as_deref() != Some(&frame.pixels) {
            self.same = 0;
            // Keep a visibly changing page responsive even when nobody
            // moves the pointer. Return to idle pacing after a short lull.
            if self.glides() {
                let now = Instant::now();
                self.active = self.active.max(now + Duration::from_millis(120));
                self.next = self.next.min(now + rest(true, 0));
            }
            // Keep the frame we just sent for comparison, without another
            // full-resolution allocation on every scroll step.
            let Packet::Pixels(sent) =
                write(&mut io::stdout().lock(), self.id, Packet::Pixels(frame))?
            else {
                unreachable!()
            };
            self.last = Some(sent.pixels);
        } else {
            self.same = self.same.saturating_add(1);
        }
        Ok(())
    }

    fn editor(
        window: &mut crate::browser::Window<'_>,
        selection: bool,
    ) -> Result<serde_json::Value> {
        match window.evaluate(&format!("{}({selection})", include_str!("editor.js"))) {
            Ok(value) => Ok(value),
            Err(error) if error.is::<Rejected>() => Ok(serde_json::Value::Null),
            Err(error) => Err(error),
        }
    }

    fn select(&mut self, browser: &mut Browser) -> Result<()> {
        if self.id.is_none() {
            return Ok(());
        }
        let value = Self::editor(&mut browser.window(&self.context), true)?;
        let text = value
            .as_str()
            .filter(|s| s.len() <= MAX_TEXT)
            .unwrap_or_default();
        if self.selection != text {
            self.selection = text.to_owned();
            self.event(E::Selection(self.selection.clone()))?;
        }
        Ok(())
    }

    pub fn control(&mut self, browser: &mut Browser, ctl: Control) -> Result<()> {
        // WebDriver sends keys to whatever has focus at dispatch. A node
        // found earlier can lose focus between actions, even within a batch.
        // Never queue a guarded action or turn it into ordinary typing.
        if matches!(ctl, Control::SignIn { .. }) {
            return self.event(E::InputInterrupted);
        }
        // Before anything waits for a page that doesn't answer: a prepared
        // sign-in ends when the owner looks away.
        match &ctl {
            Control::Web(W::Focus(focused)) => {
                self.focused = *focused;
                if !focused {
                    self.sign_in.interrupt();
                }
            }
            Control::Freeze(true) => self.sign_in.interrupt(),
            _ => {}
        }
        if self.stuck() || self.behind() || !self.waiting.is_empty() {
            // Only the place where the pointer ends up counts.
            let motion = |c: Option<&Control>| matches!(c, Some(Control::Input(Input::Motion(..))));
            if motion(Some(&ctl)) && motion(self.waiting.back()) {
                self.waiting.pop_back();
            }
            if self.waiting.len() < WAITING {
                self.waiting.push_back(ctl);
            }
            // The next picture shows that the page answers again.
            if self.capture.is_none() {
                self.next = Instant::now();
            }
            return Ok(());
        }
        if !matches!(ctl, Control::Pulse { .. }) {
            if self.active < Instant::now() {
                self.next = Instant::now();
            }
            let now = Instant::now();
            if self.glides()
                && matches!(
                    ctl,
                    Control::Input(Input::Scroll(..))
                        | Control::Web(
                            W::Click { .. }
                                | W::Key { .. }
                                | W::Text(_)
                                | W::CommitComposition(_)
                                | W::Paste(_)
                        )
                )
            {
                if self.interacting <= now && self.capture.is_none() {
                    self.next = now;
                }
                self.interacting = now + Duration::from_millis(160);
            }
            self.active = now + Duration::from_millis(850);
            self.same = 0;
        }
        if matches!(
            ctl,
            Control::Web(W::Leave | W::Focus(false)) | Control::Freeze(true)
        ) {
            self.unpoint(browser);
        }
        let mut window = browser.window(&self.context);
        if self.id.is_some() {
            // The pointer has to be there before a button asks what is
            // under it.
            if matches!(ctl, Control::Web(W::Click { .. })) {
                self.input.calm(&mut window)?;
            }
            match &ctl {
                Control::Web(W::Click {
                    button,
                    down,
                    modifiers,
                    ..
                }) => {
                    if *down {
                        let hit = point::Hit::read(&mut window, self.input.position())?;
                        self.pressed = point::Press::down(hit, &self.state, *button, *modifiers);
                        if self.pressed.is_some() {
                            return Ok(());
                        }
                    } else if self.pressed.as_ref().is_some_and(|p| p.matches(*button)) {
                        let hit = point::Hit::read(&mut window, self.input.position())?;
                        if let Some(press) = self.pressed.take()
                            && let Some(open) = press.release(hit, &window.history()?)
                        {
                            self.event(open)?;
                        }
                        return Ok(());
                    }
                }
                Control::Web(W::Leave | W::Focus(false)) | Control::Freeze(true) => {
                    self.pressed = None;
                    self.hover.clear();
                    self.cursor = mellow_surface::Pointer::Default;
                }
                _ => {}
            }
        }
        let scale_x = self.css.width() as f64 / self.size.width() as f64;
        let scale_y = self.css.height() as f64 / self.size.height() as f64;
        match ctl {
            Control::Input(Input::Resize(size)) => self.resize(browser, size, self.zoom)?,
            Control::Input(Input::Motion(x, y)) => {
                self.input
                    .motion(&mut window, self.css, x * scale_x, y * scale_y)?;
                if self.glides() {
                    self.moved = true;
                    self.point(browser)?;
                } else if self.id.is_some() {
                    let hit = point::Hit::read(&mut window, self.input.position())?;
                    if hit.link != self.hover {
                        self.hover = hit.link;
                        self.event(E::Hover(self.hover.clone()))?;
                    }
                    if hit.cursor != self.cursor {
                        self.cursor = hit.cursor;
                        self.event(E::Cursor(self.cursor))?;
                    }
                }
            }
            Control::Web(
                web @ W::Click {
                    button: mellow_surface::Button::Right,
                    down: false,
                    ..
                },
            ) if self.id.is_some() => {
                self.input.handle(&mut window, web)?;
                let (x, y) = self.input.position();
                let hit = point::Hit::read(&mut window, (x, y))?;
                self.select(browser)?;
                self.event(E::Context {
                    x: (x as f64 / scale_x).round() as i32,
                    y: (y as f64 / scale_y).round() as i32,
                    link: hit.link,
                    editable: hit.editable,
                    selection: !self.selection.is_empty(),
                })?;
            }
            Control::Input(Input::Scroll(x, y)) => {
                self.input.scroll(&mut window, x * scale_x, y * scale_y)?
            }
            Control::Web(
                web @ (W::Load(_) | W::OpenStopped(_) | W::Back | W::Forward | W::Reload { .. }),
            ) => {
                self.interacting = Instant::now();
                self.next = Instant::now();
                self.navigate(browser, web)?;
            }
            Control::Web(W::Stop) => {
                window.evaluate("window.stop()")?;
                self.loading(false)?;
            }
            Control::Web(W::Zoom(zoom)) => self.resize(browser, self.size, zoom)?,
            Control::Web(W::Find {
                text,
                forward,
                next,
            }) if self.id.is_some() => {
                let (index, total) = self.find.run(&mut window, &text, forward, next)?;
                self.select(browser)?;
                self.event(E::Matches { index, total })?;
            }
            Control::Web(W::Edit(edit @ (Edit::Copy | Edit::Cut))) if self.id.is_some() => {
                // The shell owns the clipboard and copies its last selection
                // synchronously. Never delete text a page selected since then.
                if edit == Edit::Cut
                    && !self.selection.is_empty()
                    && Self::editor(&mut window, false)? == true
                    && Self::editor(&mut window, true)?.as_str() == Some(&self.selection)
                {
                    self.input.cut(&mut window)?;
                    self.event(E::Edited)?;
                }
                self.select(browser)?;
            }
            Control::Web(W::Compare(probe)) if self.linked => {
                let reply = self.questions.ask(
                    browser,
                    &self.context,
                    self.css,
                    &mut self.input,
                    &probe,
                )?;
                self.event(E::Compared(reply))?;
            }
            Control::Bound { answer, steps } if self.linked => {
                let outcome = self.questions.deliver(
                    browser,
                    &self.context,
                    self.css,
                    (scale_x, scale_y),
                    &mut self.input,
                    (answer, steps),
                )?;
                match outcome {
                    compare::Outcome::Done => {}
                    compare::Outcome::Dropped => self.event(E::Dropped(answer))?,
                    compare::Outcome::Open(url) => self.event(E::Open {
                        url,
                        background: false,
                    })?,
                }
            }
            Control::Web(web) => {
                let edit = match &web {
                    W::Key {
                        code,
                        down: true,
                        text,
                        ..
                    } => matches!(*code, 8 | 46) || !text.is_empty(),
                    W::Text(s) | W::Paste(s) | W::CommitComposition(s) => !s.is_empty(),
                    W::Edit(Edit::Undo | Edit::Redo) => true,
                    _ => false,
                };
                let selection = matches!(
                    web,
                    W::Click { down: false, .. }
                        | W::Key { down: false, .. }
                        | W::Edit(_)
                        | W::Text(_)
                        | W::CommitComposition(_)
                        | W::Paste(_)
                );
                let edit = edit && Self::editor(&mut window, false)? != false;
                if !self.input.handle(&mut window, web)? {
                    self.event(E::Refused)?;
                } else {
                    if edit {
                        self.event(E::Edited)?;
                    }
                    if selection {
                        self.select(browser)?;
                    }
                }
            }
            Control::Freeze(state) => {
                self.frozen = state;
                if state {
                    self.input.release(&mut window)?;
                    self.last = None;
                } else {
                    self.next = Instant::now();
                }
            }
            Control::Pulse { id, document, .. } => {
                if document && !self.state.failed {
                    window.evaluate("0")?;
                } else {
                    window.history()?;
                }
                self.event(E::Pulse(id))?;
            }
            _ => self.event(E::Refused)?,
        }
        Ok(())
    }

    /// Whether a sign-in request may reach the page now. An unfocused,
    /// hidden, loading, failed or silent page gets none, and none waits
    /// for it.
    fn usable(&self) -> bool {
        self.focused && !self.frozen && !self.stuck() && !self.state.failed && !self.state.loading
    }

    fn pane<'a>(&'a self, browser: &'a mut Browser) -> Pane<'a> {
        // A pane of a linked comparison never takes a value: the same steps
        // reach the other panes. Neither does a view without its own route.
        let native = browser.fills() && self.id.is_some() && !self.linked;
        Pane {
            window: browser.window(&self.context),
            native,
        }
    }

    fn reply(&self, browser: &Browser, events: impl IntoIterator<Item = Event>) -> Result<()> {
        let Some(id) = self.id else {
            return Ok(());
        };
        let native = browser.fills() && !self.linked;
        for event in events {
            private(&mut io::stdout().lock(), id, event, native)?;
        }
        Ok(())
    }

    /// One command of the private channel. It is answered now or refused
    /// now. It never waits in a queue, and it never becomes input.
    pub fn private(&mut self, browser: &mut Browser, command: Command) -> Result<()> {
        let usable = self.usable();
        let mut sign_in = std::mem::take(&mut self.sign_in);
        let events = sign_in.command(&mut self.pane(browser), command, usable);
        self.sign_in = sign_in;
        self.reply(browser, events?)
    }

    /// Tell the shell which sign-in form has focus, if that changed.
    pub fn watch(&mut self, browser: &mut Browser) -> Result<()> {
        let usable = self.usable();
        let mut sign_in = std::mem::take(&mut self.sign_in);
        let event = sign_in.poll(&mut self.pane(browser), usable);
        self.sign_in = sign_in;
        self.reply(browser, event?)
    }

    pub fn interrupted(&mut self, browser: &mut Browser) -> Result<()> {
        let mut window = browser.window(&self.context);
        self.input = input::Input::default();
        self.input.glides = self.glides();
        window.release().context("release keys")?;
        self.event(E::InputInterrupted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::{
        ProfileCommand,
        forms::{Document, Field, Form, Purpose, Role, Secret, Target},
        write_forms,
    };

    fn target(frame_id: u64) -> Target {
        let top = "https://site.test";
        let origin = if frame_id == 0 {
            top
        } else {
            "https://other.test"
        };
        Target {
            document: Document {
                generation: 1,
                top: 1,
                frame: 1 + frame_id,
                frame_id,
                top_origin: top.into(),
                origin: origin.into(),
            },
            revision: 1,
            id: 1,
            purpose: Purpose::SignIn,
            fields: vec![Field {
                id: 2,
                role: Role::CurrentPassword,
                min: None,
                max: None,
                patterned: false,
            }],
        }
    }

    #[test]
    fn a_page_that_stays_the_same_is_asked_less_often() {
        let ms = |active, same| rest(active, same).as_millis();
        // Use of the page, and anything new on it, starts over.
        assert_eq!((ms(true, 0), ms(true, 9)), (35, 35));
        assert_eq!((ms(false, 0), ms(false, 2)), (220, 220));
        assert_eq!((ms(false, 3), ms(false, 5)), (440, 440));
        assert_eq!((ms(false, 6), ms(false, u32::MAX)), (1000, 1000));
    }

    #[test]
    fn a_private_fill_after_focus_loss_cannot_replay_as_input() -> Result<()> {
        let id = ViewId::MIN;
        let send = |action| ProfileCommand::Send {
            id,
            command: Control::Web(action),
        };
        let mut bytes = vec![];
        let typing = send(W::Text("x".into()));
        let blur = send(W::Focus(false));
        let focus = send(W::Focus(true));
        typing.write(&mut bytes)?;
        blur.write(&mut bytes)?;

        // Even a value containing a complete command line stays one value.
        let mut value = b"fixture\n".to_vec();
        send(W::Text("y".into())).write(&mut value)?;
        let fill = Command::Fill {
            ticket: 1,
            target: target(0),
            values: vec![(Role::CurrentPassword, Secret::new(value.clone())?)],
        };
        write_forms(&mut bytes, Some(id), fill)?;
        focus.write(&mut bytes)?;

        let (writer, commands) = std::sync::mpsc::sync_channel(8);
        let mut input = io::Cursor::new(&bytes);
        crate::read(true, &writer, &mut input);
        assert_eq!(input.position(), bytes.len() as u64);
        for expected in [typing, blur] {
            assert!(matches!(commands.try_recv(), Ok(crate::Turn::Host(got)) if got == expected));
        }
        // The fill has its own kind of turn. Nothing can type it later.
        let Ok(crate::Turn::Private(route, Command::Fill { values, .. })) = commands.try_recv()
        else {
            panic!("no private turn")
        };
        assert_eq!(route, id);
        assert_eq!(values[0].1.expose(), value);
        assert!(matches!(commands.try_recv(), Ok(crate::Turn::Host(got)) if got == focus));
        assert!(commands.try_recv().is_err());

        // A comparison pane stops at the frame and takes nothing after it.
        let mut pane = vec![];
        Control::Input(Input::Resize(Size::new(640, 480))).write(&mut pane)?;
        Control::Web(W::Load("https://site.test/".into())).write(&mut pane)?;
        let boundary = pane.len();
        let fill = Command::Fill {
            ticket: 1,
            target: target(0),
            values: vec![(Role::CurrentPassword, Secret::new(value)?)],
        };
        write_forms(&mut pane, None, fill)?;
        Control::Web(W::Text("y".into())).write(&mut pane)?;
        let (writer, commands) = std::sync::mpsc::sync_channel(8);
        let mut input = io::Cursor::new(&pane);
        crate::read(false, &writer, &mut input);
        assert_eq!(input.position(), boundary as u64);
        assert!(matches!(
            commands.try_recv(),
            Ok(crate::Turn::Host(ProfileCommand::Open { .. }))
        ));
        assert!(commands.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn only_a_vouching_runtime_reports_a_form_and_none_returns_a_value() -> Result<()> {
        let id = ViewId::MIN;
        let sent = |event: Event, native| private(&mut Vec::new(), id, event, native).is_ok();
        let form = |source: &Target| Event::Forms {
            document: source.document.clone(),
            revision: source.revision,
            forms: vec![Form {
                id: source.id,
                purpose: source.purpose,
                fields: source.fields.clone(),
                focused: Some(2),
            }],
            overflow: false,
        };
        let caps = |fill| {
            Event::Capabilities(Capabilities {
                fill,
                ..Capabilities::default()
            })
        };
        let top = target(0);
        for native in [false, true] {
            // A stock runtime says that it can't, and refuses.
            assert!(sent(caps(native), native));
            assert!(!sent(caps(!native), native));
            let refused = Event::Refused {
                ticket: 1,
                reason: Reason::Unsupported,
            };
            assert!(sent(refused, native));
            assert_eq!(sent(form(&top), native), native);
            let prepared = Event::Prepared {
                ticket: 1,
                target: top.clone(),
            };
            assert_eq!(sent(prepared, native), native);
            let filled = Event::Filled {
                ticket: 1,
                roles: top.roles(),
            };
            assert_eq!(sent(filled, native), native);

            // Never a frame, a save offer, a field value or more than a fill.
            assert!(!sent(form(&target(7)), native));
            let framed = Event::Prepared {
                ticket: 1,
                target: target(7),
            };
            assert!(!sent(framed, native));
            let offer = Event::Submitted {
                ticket: 1,
                source: top.clone(),
            };
            assert!(!sent(offer, native));
            let values = Event::Values {
                ticket: 1,
                values: vec![
                    (Role::Username, Secret::new(b"fixture".to_vec())?),
                    (Role::CurrentPassword, Secret::new(b"fixture".to_vec())?),
                ],
            };
            assert!(!sent(values, native));
            for more in [
                Capabilities {
                    fill: native,
                    capture: true,
                    ..Capabilities::default()
                },
                Capabilities {
                    fill: native,
                    submits: true,
                    ..Capabilities::default()
                },
                Capabilities {
                    fill: native,
                    frames: true,
                    ..Capabilities::default()
                },
            ] {
                assert!(!sent(Event::Capabilities(more), native));
            }
        }
        Ok(())
    }

    #[test]
    fn even_valid_field_and_submission_reports_cannot_leave_ladybird() -> Result<()> {
        for route in [None, Some(ViewId::MIN)] {
            let mut out = Vec::new();
            let field = Packet::Event(E::SignInField(Some(std::num::NonZeroU32::MIN)));
            assert!(write(&mut out, route, field).is_err());
            for source in [target(0), target(7)] {
                for focused in [Some(2), None] {
                    let report = Event::Forms {
                        document: source.document.clone(),
                        revision: source.revision,
                        forms: vec![Form {
                            id: source.id,
                            purpose: source.purpose,
                            fields: source.fields.clone(),
                            focused,
                        }],
                        overflow: false,
                    };
                    assert!(report.valid());
                    assert!(write(&mut out, route, Packet::Forms(report)).is_err());
                }
                let submission = Event::Submitted { ticket: 1, source };
                assert!(submission.valid());
                assert!(write(&mut out, route, Packet::Forms(submission)).is_err());
            }
            assert!(out.is_empty());
            write(&mut out, route, Packet::Event(E::Edited))?;
            assert!(!out.is_empty());
        }
        Ok(())
    }
}
