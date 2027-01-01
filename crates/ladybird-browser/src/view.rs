use crate::{
    browser::{Browser, Frozen, Rejected, State},
    compare, input, ipc, pixels, point,
    rules::{Key, Space},
};
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, Edit, Frame, Input, MAX_TEXT, Packet, ProfileReply, Size, ViewId, WebAction as W,
    WebEvent as E, web_url,
};
use serde_json::json;
use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

pub fn send(id: Option<ViewId>, packet: Packet) -> Result<()> {
    write(&mut io::stdout().lock(), id, packet)
}

fn write(out: &mut impl io::Write, id: Option<ViewId>, packet: Packet) -> Result<()> {
    // A comparison snapshot or a page script cannot attest a sign-in
    // target. Reject even well-formed reports before writing a route ID.
    ensure!(!matches!(
        packet,
        Packet::Forms(_) | Packet::Event(E::SignInField(_))
    ));
    match id {
        Some(id) => ProfileReply {
            id,
            packet: Some(packet),
        }
        .write(out),
        None => packet.write(out),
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

const STUCK: Duration = Duration::from_millis(1500);
const WAITING: usize = 512;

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
    last: Option<Vec<u8>>,
    /// A frame that the page is still working on.
    capture: Option<pixels::Capture>,
    /// What came for the page while it didn't answer.
    waiting: VecDeque<Control>,
    pub next: Instant,
    check_dialog: Instant,
    active: Instant,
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
            last: None,
            capture: None,
            waiting: VecDeque::new(),
            next: Instant::now(),
            check_dialog: Instant::now(),
            active: Instant::now() + Duration::from_secs(2),
        };
        view.event(E::Version("2026.53.0".into()))?;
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
            self.selection.clear();
            self.pressed = None;
            self.hover.clear();
            self.cursor = mellow_surface::Pointer::Default;
            self.last = None;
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

    pub fn leave(&mut self, browser: &mut Browser) {
        if let Some(capture) = self.capture.take() {
            capture.forget(browser);
        }
    }

    pub fn paint(&mut self, browser: &mut Browser) -> Result<()> {
        let now = Instant::now();
        if let Some(capture) = self.capture.take() {
            if !capture.ready(browser) {
                let age = capture.age();
                self.capture = Some(capture);
                self.next = now + Duration::from_millis(50);
                ensure!(age < ipc::TIMEOUT, Frozen);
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
            let frame = capture.finish(browser);
            self.show(browser, frame)?;
            while let Some(control) = self.waiting.pop_front() {
                self.control(browser, control)?;
            }
            return Ok(());
        }
        self.next = now + Duration::from_millis(if now < self.active { 35 } else { 220 });
        if self.frozen {
            return Ok(());
        }
        self.input.advance(&mut browser.window(&self.context))?;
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
        let mut window = browser.window(&self.context);
        self.capture = Some(pixels::capture(&mut window, self.css, self.size)?);
        Ok(())
    }

    fn show(&mut self, browser: &mut Browser, frame: Result<Frame>) -> Result<()> {
        let frame = frame?;
        let after = browser.window(&self.context).history()?;
        // A navigation between two strips must not display an old URL over
        // new content. Recheck the UI process, including same-URL reloads.
        if self.frozen
            || after.failed
            || after.document != self.state.document
            || after.url != self.state.url
            || after.stamp != self.state.stamp
        {
            return Ok(());
        }
        if self.last.as_deref() != Some(&frame.pixels) {
            self.last = Some(frame.pixels.clone());
            send(self.id, Packet::Pixels(frame))?;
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
        if self.stuck() {
            if self.waiting.len() < WAITING {
                self.waiting.push_back(ctl);
            }
            return Ok(());
        }
        if !matches!(ctl, Control::Pulse { .. }) {
            if self.active < Instant::now() {
                self.next = Instant::now();
            }
            self.active = Instant::now() + Duration::from_millis(850);
        }
        let mut window = browser.window(&self.context);
        if self.id.is_some() {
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
                if self.id.is_some() {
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
            ) => self.navigate(browser, web)?,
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

    pub fn interrupted(&mut self, browser: &mut Browser) -> Result<()> {
        let mut window = browser.window(&self.context);
        self.input = input::Input::default();
        window.release().context("release keys")?;
        self.event(E::InputInterrupted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::{
        ProfileCommand,
        forms::{Command, Document, Event, Field, Form, Purpose, Role, Secret, Target},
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
    fn a_private_fill_after_focus_loss_cannot_replay_as_input() -> Result<()> {
        let id = ViewId::MIN;
        let send = |action| ProfileCommand::Send {
            id,
            command: Control::Web(action),
        };
        let mut bytes = vec![];
        let typing = send(W::Text("x".into()));
        let blur = send(W::Focus(false));
        typing.write(&mut bytes)?;
        blur.write(&mut bytes)?;
        let boundary = bytes.len();

        // Even a value containing a complete command line stays off the queue.
        let mut value = b"fixture\n".to_vec();
        send(W::Text("y".into())).write(&mut value)?;
        let fill = Command::Fill {
            ticket: 1,
            target: target(0),
            values: vec![(Role::CurrentPassword, Secret::new(value)?)],
        };
        write_forms(&mut bytes, Some(id), fill)?;
        send(W::Focus(true)).write(&mut bytes)?;

        let (writer, commands) = std::sync::mpsc::sync_channel(8);
        let mut input = io::Cursor::new(bytes);
        crate::read(true, &writer, &mut input);
        assert_eq!(input.position(), boundary as u64);
        for expected in [typing, blur] {
            assert!(matches!(commands.try_recv(), Ok(crate::Turn::Host(got)) if got == expected));
        }
        assert!(commands.try_recv().is_err());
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
