//! Single-window comparison for the bundled guide or a developer's offline
//! site. No entry point opens a saved profile or a relay connection.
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
use std::{io::Write, sync::Arc, time::Duration};

#[cfg(all(target_os = "linux", feature = "ladybird-site"))]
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

#[cfg(feature = "ladybird-guide")]
pub(crate) fn guide(args: Vec<String>) -> Result<()> {
    let [names, zoom] = args.as_slice() else {
        anyhow::bail!("Start this comparison with --compare-guide Ladybird,Chromium 100.");
    };
    mellow_host::guide::helper().context("Build the Ladybird guide helper first.")?;
    built_in(names, zoom, "Ladybird")
}

#[cfg(feature = "mac-webkit")]
pub(crate) fn webkit(args: Vec<String>) -> Result<()> {
    let [names, zoom] = args.as_slice() else {
        anyhow::bail!("Start this check with --check-webkit-comparison Chromium,WebKit 100.");
    };
    built_in(names, zoom, "WebKit")
}

#[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
fn built_in(names: &str, zoom: &str, required: &str) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let check = required == "WebKit" || mellow_host::guide::verifying();
    let guide = runtime.block_on(mellow_probe::guide::Guide::start(check))?;
    let url = format!("http://127.0.0.1:{}/case/guide", guide.port);
    let available = Adapters::installed().for_comparison(&url, false);
    #[cfg(feature = "ladybird-guide")]
    let available = if required == "Ladybird" {
        available.for_guide()
    } else {
        available
    };
    show(available, url, names, zoom, required, &[])
}

#[cfg(all(target_os = "linux", feature = "ladybird-site"))]
pub(crate) fn run(args: Vec<String>) -> Result<()> {
    let [port, names, zoom, steps @ ..] = args.as_slice() else {
        anyhow::bail!("Start the comparison with --site DIR in the lab launcher.");
    };
    let port = port.parse::<std::num::NonZeroU16>()?;
    ensure!(
        local_only(&std::fs::read_to_string("/proc/net/dev")?),
        "The comparison needs an isolated network with only the loopback interface."
    );
    let url = format!("http://127.0.0.1:{port}/case/compare");
    show(
        Adapters::installed().for_comparison(&url, false),
        url,
        names,
        zoom,
        "Ladybird",
        steps,
    )
}

fn outcome(failure: Option<anyhow::Error>, drained: bool) -> Result<()> {
    if let Some(error) = failure {
        return Err(error);
    }
    ensure!(drained, "A comparison helper took too long to close.");
    Ok(())
}

fn finish(failure: &std::cell::RefCell<Option<anyhow::Error>>) -> Result<()> {
    let drained = mellow_host::wait_for_renderers(Duration::from_secs(2));
    outcome(failure.take(), drained)
}

#[cfg(target_os = "macos")]
fn exit(failure: &std::cell::RefCell<Option<anyhow::Error>>, root: Option<tempfile::TempDir>) {
    let code = match finish(failure) {
        Ok(()) => 0,
        Err(error) => {
            crate::report(&error);
            1
        }
    };
    // AppKit doesn't unwind show(), so its scratch profile needs to go now.
    drop(root);
    std::process::exit(code);
}

fn show(
    available: Adapters,
    url: String,
    names: &str,
    zoom: &str,
    required: &str,
    _steps: &[String],
) -> Result<()> {
    let zoom = zoom.parse::<u16>()?;
    ensure!(
        (50..=200).contains(&zoom),
        "Choose a zoom level from 50% to 200%."
    );
    let (engines, leader) = available
        .fixture_group(names, required)
        .with_context(|| format!("Choose {required} and at least one other installed engine."))?;
    #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
    let mut steps = mellow_desktop::page::comparison::SiteSteps::start(&url, engines, _steps)?;
    let root = tempfile::tempdir()?;
    let session = Arc::new(Session::from_path(root.path(), None)?);
    let updates = root.path().join("updates");
    let failure = std::rc::Rc::new(std::cell::RefCell::new(None));
    let result = failure.clone();
    #[cfg(target_os = "macos")]
    let ended = failure.clone();
    #[cfg(target_os = "macos")]
    let mut root = Some(root);
    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
    let verify = mellow_desktop::page::comparison::GuideCheck::start(
        &url,
        leader,
        required == "WebKit" || mellow_host::guide::verifying(),
    );
    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
    let checked = failure.clone();
    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
    if verify.is_some() {
        // Closing the window before the final observation must not pass.
        *failure.borrow_mut() = Some(anyhow::anyhow!("The guide check ended early."));
    }
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            // AppKit ends the process with status 0 inside terminate:, so
            // nothing after run() is reached on a Mac. GPUI first polls this
            // future once it has closed the windows.
            #[cfg(target_os = "macos")]
            cx.on_app_quit(move |_| {
                let ended = ended.clone();
                let root = root.take();
                async move { exit(&ended, root) }
            })
            .detach();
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
                    #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
                    let size = steps
                        .as_ref()
                        .map(|plan| plan.initial_size())
                        .unwrap_or_default();
                    #[cfg(not(all(target_os = "linux", feature = "ladybird-site")))]
                    let size = Default::default();
                    browser.linked = Comparison::at_size(
                        url,
                        engines,
                        leader,
                        bounds,
                        w.scale_factor(),
                        size,
                        None,
                    )
                    .map(Box::new);
                    // These checks click and type by themselves, on pages
                    // that hold nothing.
                    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
                    let mirrors = verify.is_some();
                    #[cfg(not(any(feature = "ladybird-guide", feature = "mac-webkit")))]
                    let mirrors = false;
                    #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
                    let mirrors = mirrors || steps.is_some();
                    if mirrors && let Some(scene) = &mut browser.linked {
                        scene.choose_mode(mellow_host::compare::Mode::Mirror);
                    }
                    cx.spawn(async move |entity, cx| {
                        #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
                        let mut verify = verify;
                        let mut last = String::new();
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
                                #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
                                if let Some(check) = verify.as_mut() {
                                    match check.advance(scene, cx) {
                                        Ok(false) => cx.notify(),
                                        finished => {
                                            *checked.borrow_mut() = finished.err();
                                            browser.end_comparison(cx);
                                            return None;
                                        }
                                    }
                                }
                                #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
                                if let Some(steps) = steps.as_mut() {
                                    let state = steps.advance(scene);
                                    if state != last {
                                        cx.notify();
                                    }
                                    return Some(state);
                                }
                                Some(check_status(scene).to_owned())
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
    finish(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_finished_check_with_closed_helpers_succeeds() {
        assert!(outcome(None, true).is_ok());
        assert!(outcome(None, false).is_err());
        for drained in [true, false] {
            let error = outcome(Some(anyhow::anyhow!("early")), drained).unwrap_err();
            assert_eq!(error.to_string(), "early");
        }
    }
    #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
    #[test]
    fn only_a_private_loopback_interface_is_accepted() {
        let local = "Inter-| Receive\n face | bytes\n  lo: 0 0\n";
        assert!(local_only(local));
        assert!(!local_only(&format!("{local}eth0: 0 0\n")));
        assert!(!local_only(&local.replace("lo:", "lo0:")));
        assert!(!local_only(""));
    }
}
