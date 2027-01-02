//! Persistent tab hosts and disposable comparisons use the same Ladybird
//! browser protocol. Only a profile host can open more than one view.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod browser;
mod compare;
mod find;
mod forms;
mod input;
mod ipc;
mod native;
mod pixels;
mod point;
mod rules;
mod view;

use anyhow::{Result, ensure};
use browser::{Browser, Frozen, Rejected};
use mellow_surface::{
    Control, Incoming, Input, Packet, ProfileCommand as Command, RULES_UNUSABLE, RulesUpdate,
    ViewId, WebAction, WebEvent,
};
use rules::{Key, Rules, Space, Unusable};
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
    /// A private sign-in command for one regular tab. It has no conversion
    /// to a host command, so it can't become input or wait with input.
    Private(ViewId, mellow_surface::forms::Command),
    /// Ladybird has something to say.
    Browser,
}

// Only JSON commands belong here. Stop at the first byte of a private
// MLF1 frame before the line reader buffers its body or waits for a newline.
fn ordinary<R: io::BufRead, T>(pipe: &mut R, parse: impl FnOnce(&mut R) -> Result<T>) -> Result<T> {
    ensure!(pipe.fill_buf()?.first() != Some(&b'M'));
    parse(pipe)
}

fn read(profile: bool, writer: &mpsc::SyncSender<Turn>, mut pipe: impl io::BufRead) {
    let single = ViewId::MIN;
    if profile {
        // A private frame goes to its own reader, which takes exactly its
        // length. A stock runtime hears of it too, only to refuse it.
        while let Ok(incoming) = Incoming::read(&mut pipe, Command::read) {
            let turn = match incoming {
                Incoming::Ordinary(Command::Shutdown) => break,
                Incoming::Ordinary(command) => Turn::Host(command),
                Incoming::Forms(Some(id), command) => Turn::Private(id, command),
                // Route zero is a standalone view, which a profile has none of.
                Incoming::Forms(None, _) => break,
            };
            if writer.send(turn).is_err() {
                break;
            }
        }
    } else {
        let mut size = None;
        let url = loop {
            match ordinary(&mut pipe, Control::read) {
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
        while let Ok(command) = ordinary(&mut pipe, Control::read) {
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
        read(profile, &writer, io::stdin().lock());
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

fn apply(
    browser: &mut Browser,
    views: &mut BTreeMap<ViewId, View>,
    key: Key,
    update: RulesUpdate,
) -> Result<()> {
    if !browser.set_rules(key, update)? {
        return close(browser, views, key, true);
    }
    if let Some(generation) = browser.generation(key) {
        for view in views.values().filter(|view| view.space == key) {
            view.event(WebEvent::RulesApplied(generation))?;
        }
    }
    Ok(())
}

/// One page crashed or doesn't answer. The others go on without it.
fn give_up(browser: &mut Browser, views: &mut BTreeMap<ViewId, View>, id: ViewId) -> Result<()> {
    if let Some(mut view) = views.remove(&id) {
        view.leave(browser);
        if browser.has(&view.context) {
            browser.abandon(&view.context)?;
        }
        view::gone(id)?;
        browser.combine()?;
    }
    Ok(())
}

/// Close the pages of one Space, and then no longer count its settings.
fn close(
    browser: &mut Browser,
    views: &mut BTreeMap<ViewId, View>,
    key: Key,
    failed: bool,
) -> Result<()> {
    let ids = views.iter().filter(|(_, view)| view.space == key);
    for id in ids.map(|(id, _)| *id).collect::<Vec<_>>() {
        if let Some(mut view) = views.remove(&id) {
            view.leave(browser);
            browser.close(&view.context)?;
            match failed {
                true => view.refuse()?,
                false => view::gone(id)?,
            }
        }
    }
    browser.combine()
}

fn serve(browser: &mut Browser, profile: bool, commands: mpsc::Receiver<Turn>) -> Result<()> {
    let single = ViewId::MIN;
    let mut views = BTreeMap::<ViewId, View>::new();
    'serving: loop {
        browser.beat()?;
        let mut next = Instant::now() + Duration::from_millis(250);
        let mut frozen = Vec::new();
        for (id, view) in &mut views {
            if !browser.has(&view.context) {
                ensure!(profile, "closed view");
                frozen.push(*id);
                continue;
            }
            if view.due(browser)
                && let Err(error) = view.paint(browser)
                && !error.is::<Rejected>()
            {
                ensure!(profile && error.is::<Frozen>(), error);
                frozen.push(*id);
                continue;
            }
            if let Err(error) = view.point(browser)
                && !error.is::<Rejected>()
            {
                ensure!(profile && error.is::<Frozen>(), error);
                frozen.push(*id);
                continue;
            }
            if let Err(error) = view.watch(browser)
                && !error.is::<Rejected>()
            {
                ensure!(profile && error.is::<Frozen>(), error);
                frozen.push(*id);
            }
            next = next.min(view.next);
        }
        for id in frozen {
            give_up(browser, &mut views, id)?;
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
                Ok(Turn::Private(id, command)) => {
                    // A closed tab has no route left to answer on.
                    if let Some(view) = views.get_mut(&id)
                        && let Err(error) = view.private(browser, command)
                    {
                        ensure!(profile && error.is::<Frozen>(), error);
                        give_up(browser, &mut views, id)?;
                    }
                    break;
                }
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
                    space: key,
                    id,
                    size,
                    url,
                    filtering,
                    linked,
                    ..
                } => {
                    ensure!(!views.contains_key(&id));
                    let route = profile.then_some(id);
                    // Never fall back to the rules of another Space.
                    if browser.generation(key).is_none() {
                        view::refuse(route, url)?;
                        continue;
                    }
                    let space = Space {
                        key,
                        choice: filtering,
                    };
                    let view = View::open(browser, route, size, url, space, linked)?;
                    views.insert(id, view);
                }
                Command::Rules(update) => apply(browser, &mut views, None, update)?,
                Command::RulesFor { space, update } => {
                    apply(browser, &mut views, Some(space), update)?
                }
                Command::DropSpace(space) => {
                    browser.retire(space);
                    close(browser, &mut views, Some(space), false)?;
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
                    if let Some(mut view) = views.remove(&id) {
                        view.leave(browser);
                        match browser.close(&view.context) {
                            Err(error) if profile && error.is::<Frozen>() => {
                                browser.abandon(&view.context)?
                            }
                            result => result?,
                        }
                        browser.combine()?;
                    }
                }
                Command::Send { id, command } => {
                    if let Some(view) = views.get_mut(&id)
                        && let Err(error) = view.control(browser, command)
                    {
                        if profile && error.is::<Frozen>() {
                            give_up(browser, &mut views, id)?;
                            break;
                        }
                        ensure!(error.is::<Rejected>(), error);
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

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::{Size, forms, write_forms};

    #[test]
    fn private_frames_never_enter_the_line_reader() -> Result<()> {
        for (profile, opened) in [(true, false), (false, false), (false, true)] {
            let mut bytes = vec![];
            if opened {
                Control::Input(Input::Resize(Size::new(640, 480))).write(&mut bytes)?;
                Control::Web(WebAction::Load("https://site.test/".into())).write(&mut bytes)?;
            }
            let start = bytes.len();
            write_forms(
                &mut bytes,
                profile.then_some(ViewId::MIN),
                forms::Command::Watch {
                    forms: true,
                    submits: true,
                    generation: 1,
                },
            )?;
            // No newline is needed to stop, even if a private frame is split.
            for end in [start + 1, bytes.len()] {
                let (writer, commands) = mpsc::sync_channel(4);
                let mut pipe = io::Cursor::new(&bytes[..end]);
                read(profile, &writer, &mut pipe);
                if opened {
                    assert!(matches!(
                        commands.try_recv(),
                        Ok(Turn::Host(Command::Open { .. }))
                    ));
                }
                // A regular tab takes a whole frame, on its own path. A
                // comparison pane takes none of it.
                if profile && end == bytes.len() {
                    assert_eq!(pipe.position(), end as u64);
                    assert!(matches!(
                        commands.try_recv(),
                        Ok(Turn::Private(
                            ViewId::MIN,
                            forms::Command::Watch { generation: 1, .. }
                        ))
                    ));
                } else if !profile {
                    assert_eq!(pipe.position(), start as u64);
                }
                assert!(commands.try_recv().is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn a_profile_reads_no_private_frame_without_a_route() -> Result<()> {
        let mut bytes = vec![];
        write_forms(&mut bytes, None, forms::Command::Drop { ticket: 1 })?;
        Command::Prepare(ViewId::MIN).write(&mut bytes)?;
        let (writer, commands) = mpsc::sync_channel(4);
        read(true, &writer, &mut io::Cursor::new(bytes));
        assert!(commands.try_recv().is_err());
        Ok(())
    }
}
