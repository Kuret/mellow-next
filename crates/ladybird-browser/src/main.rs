//! Persistent tab hosts and disposable comparisons use the same Ladybird
//! browser protocol. Only a profile host can open more than one view.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod browser;
mod compare;
mod find;
mod input;
mod ipc;
mod native;
mod pixels;
mod point;
mod rules;
mod view;

use anyhow::{Result, ensure};
use browser::{Browser, Rejected};
use mellow_surface::{
    Control, Input, Packet, ProfileCommand as Command, ProfileReply, RULES_UNUSABLE, ViewId,
    WebAction, WebEvent,
};
use rules::{Rules, Space, Unusable};
use std::{
    collections::BTreeMap,
    env, io,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use view::View;

// The queue holds 64 of these at most.
#[allow(clippy::large_enum_variant)]
enum Turn {
    Host(Command),
    /// Ladybird has something to say.
    Browser,
}

fn read(profile: bool, writer: &mpsc::SyncSender<Turn>) {
    let single = ViewId::MIN;
    let mut pipe = io::stdin().lock();
    if profile {
        while let Ok(command) = Command::read(&mut pipe) {
            if matches!(command, Command::Shutdown) || writer.send(Turn::Host(command)).is_err() {
                break;
            }
        }
    } else {
        let mut size = None;
        let url = loop {
            match Control::read(&mut pipe) {
                Ok(Control::Rules(update)) => {
                    if writer.send(Turn::Host(Command::Rules(update))).is_err() {
                        return;
                    }
                }
                Ok(Control::Input(Input::Resize(new))) => size = Some(new),
                Ok(Control::Web(WebAction::Load(url))) => break url,
                _ => return,
            }
        };
        let Some(size) = size else {
            return;
        };
        if writer
            .send(Turn::Host(Command::Open {
                space: None,
                id: single,
                size,
                url,
                shield: false,
                filtering: None,
                linked: true,
            }))
            .is_err()
        {
            return;
        }
        while let Ok(command) = Control::read(&mut pipe) {
            let command = match command {
                Control::Close => break,
                Control::Rules(update) => Command::Rules(update),
                command => Command::Send {
                    id: single,
                    command,
                },
            };
            if writer.send(Turn::Host(command)).is_err() {
                break;
            }
        }
    }
}

fn run() -> Result<()> {
    ensure!(env::args_os().len() == 1);
    let profile = match env::var("MELLOW_MODE") {
        Ok(mode) if mode == mellow_surface::ladybird_protocol(false) => false,
        Ok(mode) if mode == mellow_surface::ladybird_protocol(true) => true,
        _ => anyhow::bail!("launch"),
    };
    let (writer, commands) = mpsc::sync_channel(64);
    let wake = writer.clone();
    thread::spawn(move || {
        read(profile, &writer);
        // The browser can still wake this helper, so the queue stays open.
        let _ = writer.send(Turn::Host(Command::Shutdown));
    });
    // No browser runs without rules, so that none can open a page too early.
    let rules = match commands.recv() {
        Ok(Turn::Host(Command::Rules(update))) => Rules::new(None, update)?,
        Ok(Turn::Host(Command::Shutdown)) | Err(_) => return Ok(()),
        Ok(_) => return Err(Unusable.into()),
    };
    let mut browser = Browser::start(profile, rules, move || {
        // A full queue wakes the helper as well.
        let _ = wake.try_send(Turn::Browser);
    })?;
    // The host can close its reply pipe while the last frame is in flight.
    // Still ask the UI process to finish saving the profile before it exits.
    let result = serve(&mut browser, profile, commands);
    let closed = browser.shutdown();
    rules::forget();
    if result.as_ref().is_err_and(|e| {
        e.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    }) {
        return closed;
    }
    result.and(closed)
}

fn serve(browser: &mut Browser, profile: bool, commands: mpsc::Receiver<Turn>) -> Result<()> {
    let single = ViewId::MIN;
    let mut views = BTreeMap::<ViewId, View>::new();
    let mut heartbeat = Instant::now() + Duration::from_secs(1);
    'serving: loop {
        if profile && Instant::now() >= heartbeat {
            ProfileReply::heartbeat(&mut io::stdout().lock())?;
            heartbeat = Instant::now() + Duration::from_secs(1);
        }
        let mut next = Instant::now() + Duration::from_millis(250);
        for view in views.values_mut() {
            if view.next <= Instant::now()
                && let Err(error) = view.paint(browser)
                && !error.is::<Rejected>()
            {
                return Err(error);
            }
            next = next.min(view.next);
        }
        if let Err(error) = browser.tidy()
            && !error.is::<Rejected>()
        {
            return Err(error);
        }
        if browser.close_extra()?
            && !profile
            && let Some(view) = views.get(&single)
        {
            view.event(mellow_surface::WebEvent::Refused)?;
        }
        // A touchpad sends more than one step for each frame. Take all of them
        // before painting again, or they pile up.
        let mut wait = next.saturating_duration_since(Instant::now());
        let mut until = None;
        loop {
            let command = match commands.recv_timeout(wait) {
                Ok(Turn::Host(command)) => command,
                Ok(Turn::Browser) => {
                    browser.catch_up()?;
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => break 'serving,
            };
            match command {
                Command::Prepare(id) => {
                    browser.window(&browser.first()).history()?;
                    view::send(Some(id), Packet::Prepared)?;
                }
                Command::Open {
                    id,
                    size,
                    url,
                    filtering,
                    linked,
                    ..
                } => {
                    ensure!(!views.contains_key(&id));
                    let route = profile.then_some(id);
                    let space = Space {
                        key: None,
                        choice: filtering,
                    };
                    let view = View::open(browser, route, size, url, space, linked)?;
                    views.insert(id, view);
                }
                Command::Rules(update) => {
                    let key = None;
                    browser.set_rules(key, update)?;
                    if let Some(generation) = browser.generation(key) {
                        for view in views.values().filter(|view| view.space == key) {
                            view.event(WebEvent::RulesApplied(generation))?;
                        }
                    }
                }
                Command::ColorScheme(scheme)
                | Command::Send {
                    command: Control::ColorScheme(scheme),
                    ..
                } => match browser.recolor(scheme) {
                    Err(error) if !error.is::<Rejected>() => return Err(error),
                    // A page keeps the previous colors if Ladybird refuses.
                    _ => {}
                },
                Command::Send {
                    id,
                    command: Control::Close,
                } => {
                    if let Some(view) = views.remove(&id) {
                        browser.close(&view.context)?;
                        browser.combine()?;
                    }
                }
                Command::Send { id, command } => {
                    if let Some(view) = views.get_mut(&id)
                        && let Err(error) = view.control(browser, command)
                    {
                        if !error.is::<Rejected>() {
                            return Err(error);
                        }
                        view.interrupted(browser)?;
                    }
                }
                Command::Shutdown => break 'serving,
                _ => anyhow::bail!("unexpected command"),
            }
            let until = *until.get_or_insert_with(|| Instant::now() + Duration::from_millis(25));
            if Instant::now() >= until {
                break;
            }
            wait = Duration::ZERO;
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        // Never log addresses, command data, headers or page text.
        #[cfg(debug_assertions)]
        eprintln!("Ladybird adapter stopped. {error:#}");
        std::process::exit(if error.is::<Unusable>() {
            RULES_UNUSABLE
        } else {
            1
        });
    }
}
