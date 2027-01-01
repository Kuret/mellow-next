#![cfg_attr(
    all(target_os = "windows", not(feature = "ladybird-guide")),
    windows_subsystem = "windows"
)]

mod assets;
mod browser;
mod view;
use anyhow::{Context as _, Result, bail};
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use mellow_desktop::{
    color_scheme,
    incoming::{self, Inbox},
};
use mellow_session::Session;
use std::{path::PathBuf, sync::Arc, time::Duration};
use view::Shell;

struct Options {
    directory: PathBuf,
    profile: Option<PathBuf>,
    name: String,
    exit_after: Option<Duration>,
    trace: bool,
    lab: bool,
    preview: Option<String>,
    zen: Option<Vec<PathBuf>>,
}

fn options() -> Result<Options> {
    parse_options(std::env::args().skip(1))
}

fn parse_options(mut args: impl Iterator<Item = String>) -> Result<Options> {
    let mut preview = None;
    let mut zen = None;
    let mut directory = None;
    let mut profile = None;
    let mut name = "Desktop".to_owned();
    let mut exit_after = None;
    let mut trace = false;
    let mut lab = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--data" => {
                directory = Some(PathBuf::from(
                    args.next().context("Missing data directory.")?,
                ))
            }
            "--profile" => {
                profile = Some(PathBuf::from(args.next().context("Missing profile path.")?))
            }
            "--name" => name = args.next().context("Missing device label.")?,
            "--exit-after" => {
                exit_after = Some(Duration::from_secs(
                    args.next().context("Missing duration.")?.parse()?,
                ))
            }
            "--trace" => trace = true,
            "--lab" => lab = true,
            "--import-zen" => {
                let paths: Vec<_> = args.take(3).collect();
                if lab
                    || trace
                    || !(1..=2).contains(&paths.len())
                    || paths.iter().any(|path| {
                        path.is_empty()
                            || path.starts_with("--")
                            || mellow_address::page(path).is_some()
                    })
                {
                    bail!("Pass a Zen snapshot and an optional session file after --import-zen.");
                }
                zen = Some(paths.into_iter().map(PathBuf::from).collect());
                break;
            }
            _ if arg == "--preview" || mellow_address::page(&arg).is_some() => {
                let url = if arg == "--preview" {
                    args.next().context("Missing Preview address.")?
                } else {
                    arg
                };
                if lab || trace || args.next().is_some() {
                    bail!("Pass one web address as the final browser argument.");
                }
                preview = Some(
                    mellow_address::page(&url)
                        .context("Preview needs an HTTP or HTTPS address.")?
                        .url,
                );
                break;
            }
            _ => bail!(
                "Use mellow-desktop [--data DIR] [--profile FILE] [--name LABEL] [--lab] [--trace] [--exit-after SECONDS] [--preview URL | --import-zen SNAPSHOT [SESSION]]."
            ),
        }
    }
    let directory = directory
        .or_else(|| {
            let root = std::env::home_dir()?.join(if lab || trace {
                ".mellow-next-lab"
            } else {
                ".mellow-next"
            });
            let scope = option_env!("MELLOW_TRIAL")
                .and_then(|s| s.split_once('#'))
                .and_then(|(_, id)| id.parse::<mellow_model::Id>().ok());
            Some(match scope {
                Some(id) if profile.is_none() => root.join("trials").join(id.to_string()),
                _ => root,
            })
        })
        .context("Could not find a data directory.")?;
    Ok(Options {
        directory,
        profile,
        name,
        exit_after,
        trace,
        lab: lab || trace,
        preview,
        zen,
    })
}

fn report(error: &anyhow::Error) {
    let message = format!("Could not open Mellow Next. {error:#}");
    eprintln!("{message}");
    #[cfg(all(target_os = "windows", not(feature = "ladybird-guide")))]
    if !std::env::args().any(|arg| arg == "--trace") {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
        // SAFETY: both UTF-16 strings are NUL-terminated and remain alive
        // until the modal startup message has returned.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                windows_sys::w!("Mellow Next"),
                MB_ICONERROR | MB_OK,
            )
        };
    }
}

fn main() -> std::process::ExitCode {
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("Mellow Next {}", mellow_session::build_label());
        return std::process::ExitCode::SUCCESS;
    }
    // The portable comparison has no browser CLI, even if launched directly.
    #[cfg(all(
        any(feature = "ladybird-site", feature = "ladybird-guide"),
        not(feature = "ladybird-lab")
    ))]
    {
        let first = std::env::args_os().nth(1);
        let mode = first.as_deref().and_then(|s| s.to_str());
        let site = cfg!(all(target_os = "linux", feature = "ladybird-site"))
            && mode == Some("--compare-fixture");
        let guide = cfg!(feature = "ladybird-guide") && mode == Some("--compare-guide");
        if !site && !guide {
            if cfg!(feature = "ladybird-guide") {
                eprintln!("Start this comparison with --compare-guide Ladybird,Chromium 100.");
            } else {
                eprintln!("Use Mellow-Ladybird --site DIR to compare a static site.");
            }
            return std::process::ExitCode::FAILURE;
        }
    }
    #[cfg(windows)]
    mellow_host::texture_probe::install(&["--probe-d3d11"]);
    #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
    if std::env::args_os().skip(1).eq(["--check-webkit-tabs"]) {
        return mellow_desktop::page::check_webkit_tabs();
    }
    #[cfg(all(target_os = "macos", feature = "mac-webkit"))]
    if std::env::args_os().skip(1).eq(["--check-webkit-sites"]) {
        return mellow_desktop::page::comparison::check_webkit_sites();
    }
    for flag in ["--check-engines", "--check-renderers"] {
        if std::env::args_os().skip(1).any(|s| s == flag) {
            if !std::env::args_os().skip(1).eq([flag]) {
                eprintln!("Run {flag} on its own.");
                return std::process::ExitCode::FAILURE;
            }
            return mellow_desktop::engine_check::command(flag == "--check-renderers");
        }
    }
    if let Err(error) = run() {
        report(&error);
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn start_session(options: &Options) -> Result<Session> {
    if !options.lab && options.profile.is_none() {
        return Session::system_browser(&options.directory);
    }
    Session::desktop(&options.directory, options.profile.clone())
}

fn run() -> Result<()> {
    #[cfg(feature = "mac-webkit")]
    if std::env::args().nth(1).as_deref() == Some("--check-webkit-comparison") {
        return browser::sample::webkit(std::env::args().skip(2).collect());
    }
    #[cfg(feature = "ladybird-guide")]
    if std::env::args().nth(1).as_deref() == Some("--compare-guide") {
        return browser::sample::guide(std::env::args().skip(2).collect());
    }
    #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
    if std::env::args().nth(1).as_deref() == Some("--compare-fixture") {
        return browser::sample::run(std::env::args().skip(2).collect());
    }
    let options = options()?;
    let session = match start_session(&options) {
        Ok(session) => Arc::new(session),
        Err(error)
            if (options.preview.is_some() || std::env::args_os().len() == 1)
                && matches!(
                    error.downcast_ref::<std::fs::TryLockError>(),
                    Some(std::fs::TryLockError::WouldBlock)
                ) =>
        {
            return match &options.preview {
                Some(url) => incoming::forward(&options.directory, options.profile.as_deref(), url),
                None => incoming::activate(&options.directory),
            };
        }
        Err(error) => return Err(error),
    };
    // Delete what a crash left behind before any page opens. Folders that
    // another window uses are locked and stay.
    let _ = mellow_host::cleanup_temporary_profiles();
    if let Err(error) = mellow_host::keep_temporary_sites_in(&options.directory) {
        eprintln!("Couldn’t check the temporary site data from the last session. {error}");
    }
    let mut inbox = Inbox::default();
    if let Some(url) = &options.preview {
        inbox.sender().offer(url);
    }
    if !options.lab
        && inbox
            .listen(&options.directory, options.profile.as_deref())
            .is_err()
    {
        eprintln!("Mellow Next can’t receive links from other windows in this profile.");
    }
    #[cfg(any(windows, target_os = "linux"))]
    if !options.lab {
        mellow_host::acceleration::configure(session.acceleration_preference());
    }
    #[cfg(target_os = "linux")]
    if !options.lab {
        mellow_host::optional::configure(&options.directory)?;
        mellow_desktop::graphics::install();
    }
    let startup_error = std::rc::Rc::new(std::cell::RefCell::new(None));
    let failure = startup_error.clone();
    #[cfg(target_os = "windows")]
    let desktop_application = std::panic::catch_unwind(gpui_platform::application)
        .map_err(|_| anyhow::anyhow!("Windows couldn’t initialize the display."))?;
    #[cfg(not(target_os = "windows"))]
    let desktop_application = gpui_platform::application();
    if !options.lab {
        let sender = inbox.sender();
        desktop_application.on_open_urls(move |urls| {
            for url in urls {
                sender.offer(&url);
            }
        });
    }
    desktop_application
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            // AppKit can terminate inside run() on a Dock quit or a failed
            // launch. GPUI polls this hook after releasing the windows, when
            // the page helpers have been asked to flush their saved stores.
            #[cfg(target_os = "macos")]
            {
                let result = failure.clone();
                cx.on_app_quit(move |_| {
                    let result = result.clone();
                    async move {
                        mellow_host::wait_for_renderers(Duration::from_secs(8));
                        #[cfg(feature = "mac-webkit-tabs")]
                        mellow_desktop::page::finish_cookie_writes();
                        if let Some(error) = result.take() {
                            report(&error);
                            std::process::exit(1);
                        }
                    }
                })
                .detach();
            }
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    // GPUI allows only 200 ms for quit observers. Reap
                    // renderers off the UI thread before asking it to quit.
                    let background = cx.background_executor().clone();
                    cx.spawn(async move |cx| {
                        background
                            .spawn(async {
                                mellow_host::wait_for_renderers(Duration::from_secs(8))
                            })
                            .await;
                        cx.update(|cx| {
                            if cx.windows().is_empty() {
                                cx.quit();
                            }
                        });
                    })
                    .detach();
                }
            })
            .detach();
            if let Some(duration) = options.exit_after {
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(duration).await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
            let opts = window_options(cx, format!("Mellow Next · {}", options.name), options.lab);
            let result = if options.lab {
                open(cx, opts, move |w, cx| {
                    cx.new(|cx| Shell::new(session, options.name, options.trace, w, cx))
                })
            } else {
                open(cx, opts, move |w, cx| {
                    cx.new(|cx| {
                        browser::Browser::new(
                            session,
                            inbox,
                            options.zen,
                            options.directory.join("updates"),
                            w,
                            cx,
                        )
                    })
                })
            };
            cx.spawn(async move |cx| {
                let opened = result.await;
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
    // Native termination and --exit-after can end the event loop without
    // delivering the last window callback.
    mellow_host::wait_for_renderers(Duration::from_secs(2));
    if let Some(error) = startup_error.take() {
        return Err(error);
    }
    Ok(())
}

fn window_options(cx: &App, title: String, lab: bool) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1170.), px(772.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(680.), px(440.))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: !lab,
            traffic_light_position: (!lab).then_some(gpui::point(px(16.), px(21.))),
        }),
        window_decorations: (!lab).then_some(gpui::WindowDecorations::Client),
        app_id: Some(
            if lab {
                "app.mellownext.lab"
            } else {
                "app.mellownext"
            }
            .into(),
        ),
        ..Default::default()
    }
}

fn open<V: gpui::Render + 'static>(
    cx: &mut App,
    opts: WindowOptions,
    build: impl FnOnce(&mut gpui::Window, &mut App) -> gpui::Entity<V> + 'static,
) -> gpui::Task<anyhow::Result<()>> {
    color_scheme::start(cx);
    let task = cx.open_window(opts, |window, cx| {
        color_scheme::follow(window);
        build(window, cx)
    });
    cx.spawn(async move |_| task.await.map(drop))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Options> {
        parse_options(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn accept_exactly_one_final_http_address() {
        for args in [
            vec!["https://Example.org"],
            vec!["--data", "dir", "--preview", "https://example.org/"],
            vec!["--preview", "https://example.org/"],
        ] {
            assert_eq!(
                parse(&args).unwrap().preview.as_deref(),
                Some("https://example.org/")
            );
        }
        for args in [
            vec!["--preview"],
            vec!["--preview", "file:///tmp/test"],
            vec!["--preview", "https://name@a.test"],
            vec!["--preview", "--profile"],
            vec!["--preview", "https://example.org", "--data", "override"],
            vec!["--lab", "https://a.test"],
            vec!["--trace", "--preview", "https://example.org/"],
            vec!["https://a.test", "https://b.test"],
            vec!["example.org"],
        ] {
            assert!(parse(&args).is_err());
        }
        assert!(parse(&["--lab"]).unwrap().preview.is_none());
        assert!(parse(&[]).unwrap().preview.is_none());
    }
    #[test]
    fn review_zen_is_explicit_and_never_part_of_a_link_or_lab_session() {
        let options = parse(&["--data", "dir", "--import-zen", "zen-sessions.jsonlz4"]).unwrap();
        assert_eq!(
            options.zen,
            Some(vec![PathBuf::from("zen-sessions.jsonlz4")])
        );
        let pair = parse(&[
            "--import-zen",
            "open tabs/previous.jsonlz4",
            "zen-sessions.jsonlz4",
        ])
        .unwrap();
        assert_eq!(
            pair.zen,
            Some(vec![
                PathBuf::from("open tabs/previous.jsonlz4"),
                PathBuf::from("zen-sessions.jsonlz4")
            ])
        );
        assert!(options.preview.is_none());
        for args in [
            vec!["--import-zen"],
            vec!["--import-zen", "first", "second", "third"],
            vec!["--import-zen", "first", "--preview"],
            vec!["--import-zen", "first", ""],
            vec!["--import-zen", "https://example.test/"],
            vec!["--import-zen", "--lab"],
            vec!["--lab", "--import-zen", "session"],
            vec!["--trace", "--import-zen", "session"],
            vec!["--import-zen", "file", "https://example.test/"],
            vec!["https://example.test/", "--import-zen", "session"],
        ] {
            assert!(parse(&args).is_err());
        }
        assert!(parse(&[]).unwrap().zen.is_none());
    }
    #[test]
    fn a_running_profile_can_be_distinguished_from_an_invalid_one() {
        let dir = tempfile::tempdir().unwrap();
        let _owner = Session::desktop(dir.path(), None).unwrap();
        let err = Session::desktop(dir.path(), None).err().unwrap();
        assert!(matches!(
            err.downcast_ref::<std::fs::TryLockError>(),
            Some(std::fs::TryLockError::WouldBlock)
        ));
    }
}
