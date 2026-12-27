//! One sandboxed CEF browser process per storage partition. These handles
//! exist on the UI thread only. No cookie data is serialized by Mellow.
use super::*;
use mellow_surface::{ProfileCommand, ViewId};
use std::collections::BTreeMap;

const MAX_VIEWS: usize = 32;

pub(super) fn run(saved: bool) -> Result<()> {
    let (to_ui, commands) = mpsc::sync_channel(256);
    thread::spawn(move || {
        let mut reader = BufReader::new(io::stdin().lock());
        while let Ok(message) = ProfileCommand::read(&mut reader) {
            let done = message == ProfileCommand::Shutdown;
            if to_ui.send(message).is_err() || done {
                break;
            }
        }
    });
    let writer = output::Writer::start();
    let mut profile = if saved {
        request_context_get_global_context()
    } else {
        request_context_create_context(Some(&RequestContextSettings::default()), None)
    }
    .context("CEF could not open this partition.")?;
    ensure!(
        CefString::from(&profile.cache_path())
            .to_string()
            .is_empty()
            != saved,
        "Chromium could not use the requested storage."
    );
    let mut views = BTreeMap::<ViewId, view::View>::new();
    let mut highest = 0;
    loop {
        do_message_loop_work();
        views.retain(|id, view| {
            view.tick();
            if view.closed() {
                view.state.output.close();
                writer.closed(*id);
                false
            } else {
                true
            }
        });
        let delay = if views.is_empty() { 25 } else { 3 };
        match commands.recv_timeout(Duration::from_millis(delay)) {
            Ok(ProfileCommand::Open {
                id,
                size,
                url,
                shield,
            }) => {
                if id.get() <= highest {
                    break;
                }
                highest = id.get();
                if views.len() >= MAX_VIEWS {
                    writer.closed(id);
                    continue;
                }
                let output = writer.open(Some(id));
                match view::View::new(size, url, output.clone(), true, shield, Some(&mut profile)) {
                    Ok(view) => {
                        views.insert(id, view);
                    }
                    Err(_) => {
                        output.close();
                        writer.closed(id);
                    }
                }
            }
            Ok(ProfileCommand::Send { id, command }) => {
                if matches!(command, Control::Pulse { .. }) {
                    writer.heartbeat();
                }
                if let Some(view) = views.get_mut(&id) {
                    view.dispatch(command);
                }
            }
            Ok(ProfileCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    for view in views.values_mut() {
        view.close();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while views.values().any(|v| !v.closed()) && Instant::now() < deadline {
        do_message_loop_work();
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}
