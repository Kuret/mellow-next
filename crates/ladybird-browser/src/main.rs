//! Single-use adapter for the Windows Ladybird alpha. Linux runs the same
//! protocol tests against the corresponding official AppImage.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod driver;
mod input;
mod pixels;

use anyhow::{Context, Result, ensure};
use driver::Driver;
use mellow_surface::{Control, Input, Packet, Size, WebAction, WebEvent, unsafe_text, web_url};
use serde_json::json;
use std::{
    env, io,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

fn event(message: WebEvent) -> Result<()> {
    Packet::Event(message).write(&mut io::stdout().lock())
}

#[derive(Default)]
struct Location {
    url: String,
    title: String,
    back: usize,
    forward: usize,
}

impl Location {
    fn loading(&self, running: bool) -> Result<()> {
        event(WebEvent::Loading {
            running,
            back: self.back > 0,
            forward: self.forward > 0,
        })
    }

    fn observe(&mut self, url: String, title: String) -> Result<()> {
        if self.url != url {
            if !self.url.is_empty() {
                self.back += 1;
                self.forward = 0;
            }
            self.url = url;
            self.title.clear();
            // The driver does not prove the HTTP method. No captured
            // location is eligible for a tab, a preview handoff or history.
            event(WebEvent::Address {
                url: self.url.clone(),
                share: false,
                same_document: false,
            })?;
            self.loading(false)?;
        }
        let title = title
            .chars()
            .filter(|c| !unsafe_text(*c))
            .take(256)
            .collect::<String>();
        if title != self.title {
            self.title = title;
            event(WebEvent::Title {
                url: self.url.clone(),
                title: self.title.clone(),
            })?;
        }
        Ok(())
    }
}

struct View {
    driver: Driver,
    size: Size,
    input: input::Input,
    location: Location,
    last: Option<String>,
    frozen: bool,
}

impl View {
    fn resize(&mut self, size: Size) -> Result<()> {
        self.input.release(&mut self.driver)?;
        let frame = self.driver.post(
            "/window/rect",
            json!({"width":size.width(),"height":size.height()}),
        )?;
        ensure!(frame["width"] == size.width() && frame["height"] == size.height());
        self.size = size;
        self.last = None;
        Ok(())
    }

    fn navigate(&mut self, action: WebAction) -> Result<()> {
        self.input.release(&mut self.driver)?;
        self.location.loading(true)?;
        let old = &mut self.location;
        match action {
            WebAction::Load(url) => {
                ensure!(web_url(&url));
                self.driver.post("/url", json!({"url":url}))?;
            }
            WebAction::Reload { .. } => {
                self.driver.post("/refresh", json!({}))?;
            }
            WebAction::Back | WebAction::Forward => {
                let back = matches!(action, WebAction::Back);
                self.driver
                    .post(if back { "/back" } else { "/forward" }, json!({}))?;
                if !old.url.is_empty() && self.driver.get("/url")? != old.url {
                    if back {
                        old.back = old.back.saturating_sub(1);
                        old.forward += 1;
                    } else {
                        old.forward = old.forward.saturating_sub(1);
                        old.back += 1;
                    }
                    old.url.clear();
                }
            }
            _ => unreachable!(),
        }
        self.last = None;
        if let Some(url) = self.driver.get("/url")?.as_str().filter(|s| web_url(s))
            && old.url == url
        {
            event(WebEvent::Address {
                url: url.to_owned(),
                share: false,
                same_document: false,
            })?;
            old.loading(false)?;
        }
        Ok(())
    }

    fn paint(&mut self) -> Result<()> {
        // The stock driver enables popups. Never leave a second page running
        // unseen, nor switch Mellow to a page that opened its own window.
        let handles = self.driver.get("/window/handles")?;
        ensure!(handles.as_array().is_some_and(|x| x.len() == 1));
        let before = self.driver.get("/url")?;
        let url = before.as_str().context("address")?;
        ensure!(web_url(url));
        let title = self.driver.get("/title")?;
        let picture = self.driver.get("/screenshot")?;
        if self.driver.get("/url")? != before {
            return Ok(());
        }
        self.location
            .observe(url.to_string(), title.as_str().context("title")?.to_owned())?;
        let data = picture.as_str().context("image")?;
        if self.last.as_deref() != Some(data) {
            let frame = pixels::decode(data, self.size)?;
            Packet::Pixels(frame).write(&mut io::stdout().lock())?;
            if let serde_json::Value::String(data) = picture {
                self.last = Some(data);
            }
        }
        Ok(())
    }

    fn control(&mut self, ctl: Control) -> Result<()> {
        use WebAction as W;
        match ctl {
            Control::Input(Input::Resize(size)) => self.resize(size)?,
            Control::Input(Input::Motion(x, y)) => {
                self.input.motion(&mut self.driver, self.size, x, y)?
            }
            Control::Input(Input::Scroll(x, y)) => self.input.scroll(&mut self.driver, x, y)?,
            Control::Web(web @ (W::Load(_) | W::Back | W::Forward | W::Reload { .. })) => {
                self.navigate(web)?
            }
            Control::Web(web) => {
                if !self.input.handle(&mut self.driver, web)? {
                    event(WebEvent::Refused)?;
                }
            }
            Control::Freeze(state) => {
                self.frozen = state;
                if state {
                    self.input.release(&mut self.driver)?;
                }
            }
            Control::Pulse { id, .. } => {
                self.driver.get("/url")?;
                event(WebEvent::Pulse(id))?;
            }
            _ => event(WebEvent::Refused)?,
        }
        Ok(())
    }
}

fn run() -> Result<()> {
    ensure!(
        env::var("MELLOW_MODE").as_deref() == Ok("ladybird-browser-1") && env::args_os().len() == 1
    );
    let mut pipe = io::stdin().lock();
    let Control::Input(Input::Resize(size)) = Control::read(&mut pipe)? else {
        anyhow::bail!("size")
    };
    let Control::Web(WebAction::Load(url)) = Control::read(&mut pipe)? else {
        anyhow::bail!("address")
    };
    ensure!(web_url(&url));
    drop(pipe);
    let (sender, commands) = mpsc::sync_channel(64);
    thread::spawn(move || {
        let mut pipe = io::stdin().lock();
        while let Ok(ctl) = Control::read(&mut pipe) {
            if matches!(ctl, Control::Close) || sender.send(ctl).is_err() {
                break;
            }
        }
    });
    let mut view = View {
        driver: Driver::open()?,
        size,
        input: input::Input::default(),
        location: Location::default(),
        last: None,
        frozen: false,
    };
    view.resize(size)?;
    view.navigate(WebAction::Load(url))?;
    let mut next = Instant::now();
    let mut active = next + Duration::from_secs(2);
    loop {
        if Instant::now() >= next {
            if !view.frozen {
                view.paint()?;
            }
            let interval = if Instant::now() < active { 40 } else { 350 };
            next = Instant::now() + Duration::from_millis(interval);
        }
        match commands.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(command) => {
                if !matches!(command, Control::Pulse { .. }) {
                    if active < Instant::now() {
                        next = Instant::now();
                    }
                    active = Instant::now() + Duration::from_millis(750);
                }
                view.control(command)?;
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => (),
        }
    }
    view.driver.close();
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        // Never log page addresses, titles, user input, or WebDriver replies.
        #[cfg(debug_assertions)]
        eprintln!("Ladybird adapter stopped. {error:#}");
        let _ = error;
        std::process::exit(1);
    }
}
