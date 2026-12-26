#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod view;
use anyhow::{Context as _, Result, bail};
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use mellow_session::Session;
use std::{path::PathBuf, sync::Arc, time::Duration};
use view::Shell;

struct Options {
    directory: PathBuf,
    profile: Option<PathBuf>,
    name: String,
    exit_after: Option<Duration>,
    trace: bool,
}

fn options() -> Result<Options> {
    let mut args = std::env::args().skip(1);
    let mut directory = None;
    let mut profile = None;
    let mut name = "Desktop".to_owned();
    let mut exit_after = None;
    let mut trace = false;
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
            _ => bail!(
                "Use mellow-desktop [--data DIR] [--profile FILE] [--name LABEL] [--trace] [--exit-after SECONDS]."
            ),
        }
    }
    let directory = directory
        .or_else(|| std::env::home_dir().map(|p| p.join(".mellow-next-lab")))
        .context("Choose a data directory.")?;
    Ok(Options {
        directory,
        profile,
        name,
        exit_after,
        trace,
    })
}

fn main() -> Result<()> {
    let options = options()?;
    let session = Arc::new(Session::from_path(&options.directory, options.profile)?);
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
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
        let bounds = Bounds::centered(None, size(px(1170.), px(772.)), cx);
        let title = format!("Mellow Next · {}", options.name);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(860.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                app_id: Some("app.mellownext.lab".into()),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| Shell::new(session, options.name, options.trace, window, cx))
            },
        );
        cx.spawn(async move |cx| {
            let opened = result.await;
            cx.update(|cx| match opened {
                Ok(_) => cx.activate(true),
                Err(error) => {
                    eprintln!("Could not open the desktop window. {error}");
                    cx.quit();
                }
            });
        })
        .detach();
    });
    Ok(())
}
