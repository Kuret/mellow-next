//! Single-window comparison for a developer's offline site. This entry
//! point has no path to a profile, incoming links, the keyring or a relay.
use super::Browser;
use crate::{assets, open, window_options};
use anyhow::{Context as _, Result, ensure};
use gpui::{App, AppContext};
use mellow_desktop::{
    incoming::Inbox,
    layout,
    page::{Adapters, comparison::Comparison},
};
use mellow_session::Session;
use std::{io::Write, num::NonZeroU16, sync::Arc, time::Duration};

fn local_only(interfaces: &str) -> bool {
    // Refuse to start even the other panes on a connected machine.
    interfaces
        .lines()
        .skip(2)
        .map(|line| line.split_once(':').map(|(name, _)| name.trim()))
        .eq([Some("lo")])
}

fn check_status(scene: &Comparison) -> &'static str {
    if scene.panes.iter().any(|pane| pane.failed) {
        "failed"
    } else if scene.can_link() && scene.panes.iter().all(|pane| pane.css_viewport().is_some()) {
        "ready"
    } else {
        "loading"
    }
}

pub(crate) fn run(args: Vec<String>) -> Result<()> {
    let [port, names, zoom] = args.as_slice() else {
        anyhow::bail!("Start the comparison with scripts/ladybird-window.sh --site DIR.");
    };
    let port = port.parse::<NonZeroU16>()?;
    let zoom = zoom.parse::<u16>()?;
    ensure!(
        (50..=200).contains(&zoom),
        "Choose a zoom level from 50% to 200%."
    );
    ensure!(
        local_only(&std::fs::read_to_string("/proc/net/dev")?),
        "The comparison needs an isolated network with only the loopback interface."
    );
    let url = format!("http://127.0.0.1:{port}/case/compare");
    let (engines, leader) = Adapters::installed()
        .for_comparison(&url)
        .fixture_group(names)
        .context("Choose Ladybird and at least one other installed engine.")?;
    let root = tempfile::tempdir()?;
    let session = Arc::new(Session::from_path(root.path(), None)?);
    let updates = root.path().join("updates");
    let failure = std::rc::Rc::new(std::cell::RefCell::new(None));
    let result = failure.clone();
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let opts = window_options(cx, "Compare engines · Mellow Next".into(), false);
            let task = open(cx, opts, move |w, cx| {
                cx.new(|cx| {
                    let mut browser = Browser::new(session, Inbox::default(), None, updates, w, cx);
                    let bounds = layout::canvas(
                        w.viewport_size(),
                        browser.prefs.sidebar_width,
                        browser.prefs.right_side,
                        true,
                        false,
                    );
                    browser.linked =
                        Comparison::new(url, engines, leader, bounds, w.scale_factor())
                            .map(Box::new);
                    cx.spawn(async move |entity, cx| {
                        let mut last = "";
                        let mut initial_zoom = (zoom != 100).then_some(zoom);
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(100))
                                .await;
                            let Ok(Some(state)) = entity.update(cx, |browser, cx| {
                                let scene = browser.linked.as_deref_mut()?;
                                // Apply the requested zoom only after every engine
                                // has loaded. Startup navigations can reset it.
                                if scene.can_link()
                                    && let Some(percent) = initial_zoom.take()
                                {
                                    scene.set_zoom(percent);
                                    cx.notify();
                                }
                                Some(check_status(scene))
                            }) else {
                                cx.update(|cx| cx.quit());
                                break;
                            };
                            // The driver can wait for every pane to present a frame
                            // without guessing at load times or looking at page pixels.
                            if last != state {
                                let _ = writeln!(std::io::stdout(), "MELLOW_SAMPLE {state}");
                                last = state;
                            }
                        }
                    })
                    .detach();
                    browser
                })
            });
            cx.spawn(async move |cx| {
                let opened = task.await;
                cx.update(|cx| match opened {
                    Ok(_) => cx.activate(true),
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        cx.quit();
                    }
                });
            })
            .detach();
        });
    mellow_host::wait_for_renderers(Duration::from_secs(2));
    if let Some(error) = result.take() {
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_private_loopback_interface_is_accepted() {
        let local = "Inter-| Receive\n face | bytes\n  lo: 0 0\n";
        assert!(local_only(local));
        assert!(!local_only(&format!("{local}eth0: 0 0\n")));
        assert!(!local_only(&local.replace("lo:", "lo0:")));
        assert!(!local_only(""));
    }
}
