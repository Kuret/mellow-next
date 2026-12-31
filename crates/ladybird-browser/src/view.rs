use crate::{
    browser::{Browser, Rejected, State},
    input, pixels,
};
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, Input, Packet, ProfileReply, Size, ViewId, WebAction as W, WebEvent as E,
    compare::{Reason, Reply},
    web_url,
};
use serde_json::json;
use std::{
    io,
    time::{Duration, Instant},
};

pub fn send(id: Option<ViewId>, packet: Packet) -> Result<()> {
    let mut out = io::stdout().lock();
    match id {
        Some(id) => ProfileReply {
            id,
            packet: Some(packet),
        }
        .write(&mut out),
        None => packet.write(&mut out),
    }
}

pub struct View {
    pub context: String,
    id: Option<ViewId>,
    input: input::Input,
    size: Size,
    css: Size,
    zoom: u16,
    state: State,
    destination: String,
    frozen: bool,
    last: Option<Vec<u8>>,
    pub next: Instant,
    active: Instant,
}

impl View {
    pub fn open(
        browser: &mut Browser,
        id: Option<ViewId>,
        size: Size,
        url: String,
    ) -> Result<Self> {
        ensure!(web_url(&url));
        let context = if id.is_some() {
            browser.new_tab()?
        } else {
            browser.first()
        };
        let mut view = Self {
            context,
            id,
            input: input::Input::default(),
            size,
            css: size,
            zoom: 100,
            state: State::default(),
            destination: url.clone(),
            frozen: false,
            last: None,
            next: Instant::now(),
            active: Instant::now() + Duration::from_secs(2),
        };
        view.event(E::Version("2026.53.0".into()))?;
        view.resize(browser, size, 100)?;
        view.navigate(browser, W::Load(url))?;
        Ok(view)
    }

    pub fn event(&self, event: E) -> Result<()> {
        send(self.id, Packet::Event(event))
    }

    fn resize(&mut self, browser: &mut Browser, size: Size, zoom: u16) -> Result<()> {
        let mut window = browser.window(&self.context);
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
        let mut window = browser.window(&self.context);
        self.input.release(&mut window)?;
        self.loading(true)?;
        self.state.loading = true;
        self.state.failed = false;
        match action {
            W::Load(url) => {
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
        let changed = self.state.url != state.url
            || self.state.document != state.document
            || self.state.failed
            || self.state.share != state.share;
        if changed {
            let same_document = !state.document.is_empty() && state.document == self.state.document;
            self.event(E::Address {
                url: state.url.clone(),
                share: state.share,
                same_document,
            })?;
            self.destination.clone_from(&state.url);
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

    pub fn paint(&mut self, browser: &mut Browser) -> Result<()> {
        let now = Instant::now();
        self.next = now + Duration::from_millis(if now < self.active { 35 } else { 220 });
        if self.frozen {
            return Ok(());
        }
        let state = browser.window(&self.context).history()?;
        let valid = !state.failed && web_url(&state.url);
        self.update(state)?;
        if !valid {
            return Ok(());
        }
        let mut window = browser.window(&self.context);
        let frame = pixels::capture(&mut window, self.css, self.size)?;
        // A navigation between two strips must not display an old URL over
        // new content. Recheck the UI process, including same-URL reloads.
        let after = window.history()?;
        if after.failed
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

    pub fn control(&mut self, browser: &mut Browser, ctl: Control) -> Result<()> {
        if !matches!(ctl, Control::Pulse { .. }) {
            if self.active < Instant::now() {
                self.next = Instant::now();
            }
            self.active = Instant::now() + Duration::from_millis(850);
        }
        let mut window = browser.window(&self.context);
        let scale_x = self.css.width() as f64 / self.size.width() as f64;
        let scale_y = self.css.height() as f64 / self.size.height() as f64;
        match ctl {
            Control::Input(Input::Resize(size)) => self.resize(browser, size, self.zoom)?,
            Control::Input(Input::Motion(x, y)) => {
                self.input
                    .motion(&mut window, self.css, x * scale_x, y * scale_y)?
            }
            Control::Input(Input::Scroll(x, y)) => {
                self.input.scroll(&mut window, x * scale_x, y * scale_y)?
            }
            Control::Web(web @ (W::Load(_) | W::Back | W::Forward | W::Reload { .. })) => {
                self.navigate(browser, web)?
            }
            Control::Web(W::Stop) => {
                window.evaluate("window.stop()")?;
                self.loading(false)?;
            }
            Control::Web(W::Zoom(zoom)) => self.resize(browser, self.size, zoom)?,
            Control::Web(W::Compare(probe)) => {
                let reply = match window.evaluate(&probe.expression()) {
                    Ok(value) => value
                        .as_str()
                        .and_then(Reply::parse)
                        .filter(|r| r.id() == probe.id),
                    Err(error) if error.is::<Rejected>() => None,
                    Err(error) => return Err(error),
                };
                self.event(E::Compared(
                    reply.unwrap_or_else(|| Reply::stopped(probe.id, Reason::Interrupted)),
                ))?;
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
                    W::Edit(mellow_surface::Edit::Undo | mellow_surface::Edit::Redo) => true,
                    _ => false,
                };
                if !self.input.handle(&mut window, web)? {
                    self.event(E::Refused)?;
                } else if edit {
                    self.event(E::Edited)?;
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
