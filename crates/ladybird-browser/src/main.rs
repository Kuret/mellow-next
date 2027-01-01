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
mod view;

use anyhow::{Result, ensure};
use browser::{Browser, Rejected};
use mellow_surface::{
    Control, Input, Packet, ProfileCommand as Command, ProfileReply, ViewId, WebAction,
};
use std::{
    collections::BTreeMap,
    env, io,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use view::View;

fn run() -> Result<()> {
    ensure!(env::args_os().len() == 1);
    let profile = match env::var("MELLOW_MODE") {
        Ok(mode) if mode == mellow_surface::ladybird_protocol(false) => false,
        Ok(mode) if mode == mellow_surface::ladybird_protocol(true) => true,
        _ => anyhow::bail!("launch"),
    };
    let single = ViewId::MIN;
    let (writer, commands) = mpsc::sync_channel(64);
    thread::spawn(move || {
        let mut pipe = io::stdin().lock();
        if profile {
            while let Ok(command) = Command::read(&mut pipe) {
                if matches!(command, Command::Shutdown) || writer.send(command).is_err() {
                    break;
                }
            }
        } else {
            let Ok(Control::Input(Input::Resize(size))) = Control::read(&mut pipe) else {
                return;
            };
            let Ok(Control::Web(WebAction::Load(url))) = Control::read(&mut pipe) else {
                return;
            };
            if writer
                .send(Command::Open {
                    space: None,
                    id: single,
                    size,
                    url,
                    shield: false,
                    filtering: None,
                    linked: true,
                })
                .is_err()
            {
                return;
            }
            while let Ok(command) = Control::read(&mut pipe) {
                if matches!(command, Control::Close)
                    || writer
                        .send(Command::Send {
                            id: single,
                            command,
                        })
                        .is_err()
                {
                    break;
                }
            }
        }
    });
    let mut browser = Browser::start(profile)?;
    // The host can close its reply pipe while the last frame is in flight.
    // Still ask the UI process to finish saving the profile before it exits.
    let result = serve(&mut browser, profile, commands);
    let closed = browser.shutdown();
    if result.as_ref().is_err_and(|e| {
        e.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    }) {
        return closed;
    }
    result.and(closed)
}

fn serve(browser: &mut Browser, profile: bool, commands: mpsc::Receiver<Command>) -> Result<()> {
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
            match commands.recv_timeout(wait) {
                Ok(
                    Command::RulesFor { .. }
                    | Command::DropSpace(_)
                    | Command::Open { space: Some(_), .. },
                ) => anyhow::bail!("Unsupported Space policy"),
                Ok(Command::Prepare(id)) => {
                    browser.window(&browser.first()).history()?;
                    view::send(Some(id), Packet::Prepared)?;
                }
                Ok(Command::Open {
                    space: None,
                    id,
                    size,
                    url,
                    linked,
                    ..
                }) => {
                    ensure!(!views.contains_key(&id));
                    let view = View::open(browser, profile.then_some(id), size, url, linked)?;
                    views.insert(id, view);
                }
                Ok(
                    Command::ColorScheme(scheme)
                    | Command::Send {
                        command: Control::ColorScheme(scheme),
                        ..
                    },
                ) => match browser.recolor(scheme) {
                    Err(error) if !error.is::<Rejected>() => return Err(error),
                    // A page keeps the previous colors if Ladybird refuses.
                    _ => {}
                },
                Ok(Command::Send {
                    id,
                    command: Control::Close,
                }) => {
                    if let Some(view) = views.remove(&id) {
                        browser.close(&view.context)?;
                    }
                }
                Ok(Command::Send { id, command }) => {
                    if let Some(view) = views.get_mut(&id)
                        && let Err(error) = view.control(browser, command)
                    {
                        if !error.is::<Rejected>() {
                            return Err(error);
                        }
                        view.interrupted(browser)?;
                    }
                }
                Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => break 'serving,
                Err(RecvTimeoutError::Timeout) => break,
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
        let _ = error;
        std::process::exit(1);
    }
}
