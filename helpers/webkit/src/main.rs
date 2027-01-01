//! A single network session per Mellow site-data lease. Only the helper
//! creates toplevels. HTML titles never become a Wayland routing key.
mod download;
mod dropdown;
mod filtering;
mod find;
mod forms;
mod input;
mod input_order;
mod inspector;
mod lists;
mod page;
mod policy;
mod reader;
mod rules;
mod session;
mod upload;

use anyhow::{Context, Result, ensure};
use mellow_surface::{
    ColorScheme, Control, Incoming, Packet, ProfileCommand, ProfileReply, RULES_UNUSABLE, ViewId,
    WebEvent,
};
use page::Page;
use std::{cell::RefCell, rc::Rc};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    io::{self, Write},
    os::fd::AsFd,
    path::PathBuf,
    thread,
    time::Duration,
};
use webkit6::{functions, glib, gtk};

fn version() -> (u32, u32, u32) {
    (
        functions::major_version(),
        functions::minor_version(),
        functions::micro_version(),
    )
}

// The supervisor stops reading when it asks us to exit. Late UI callbacks
// must not abort the storage drain with a broken-pipe error.
thread_local! {
    static CLOSING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy)]
struct Output(ViewId);

impl Output {
    fn send(self, event: WebEvent) {
        if event.valid() {
            self.write(Some(Packet::Event(event)));
        }
    }

    fn write(self, packet: Option<Packet>) {
        if CLOSING.get() {
            return;
        }
        let mut out = io::stdout().lock();
        let private = matches!(
            packet,
            Some(Packet::Forms(mellow_surface::forms::Event::Values { .. }))
        );
        let reply = ProfileReply { id: self.0, packet };
        // Standard output keeps its last write in a buffer. A login goes
        // around it, still in order and under the same lock.
        let sent = if private {
            out.flush()
                .and_then(|()| out.as_fd().try_clone_to_owned())
                .map_err(Into::into)
                .and_then(|pipe| reply.write(&mut std::fs::File::from(pipe)))
        } else {
            reply.write(&mut out)
        };
        if sent.is_err() {
            // The profile supervisor and its display are gone.
            std::process::exit(1);
        }
    }
}

// WebKit reads GTK's preference on this private display, and every open
// view follows a change. It never darkens a page without dark styles.
fn follow(scheme: ColorScheme) {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(scheme == ColorScheme::Dark);
    }
}

/// No page has been opened. The supervisor can offer older rules.
fn refuse<T>(error: anyhow::Error) -> T {
    eprintln!("WebKit couldn't use its blocking rules. {error:#}");
    std::process::exit(RULES_UNUSABLE)
}

fn ready(gate: &rules::Gate) {
    if gate.current(None).is_none() {
        refuse(anyhow::anyhow!("They did not arrive."))
    }
}

fn main() -> Result<()> {
    let (a, b, c) = version();
    ensure!(
        (a, b, c) >= (2, 54, 6),
        "WebKitGTK 2.54.6 or later is required."
    );
    let mut args = env::args_os().skip(1);
    if let Some(command) = args.next() {
        if command == "--probe" {
            println!("{}", mellow_surface::webkit_protocol());
            return Ok(());
        }
        if command == "--version" {
            println!("WebKitGTK {a}.{b}.{c}");
            return Ok(());
        }
        ensure!(command == "--compile-ahead", "Unknown WebKit option.");
        let names = args
            .map(|name| name.into_string())
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| anyhow::anyhow!("Invalid list name."))?;
        // New threads inherit this, so it covers WebKit's compiler too.
        rustix::process::nice(19)?;
        let folder =
            PathBuf::from(env::var_os(mellow_surface::RULES_DIR).context("Missing rules folder.")?);
        let lists = lists::Lists::open(&folder, &format!("{a}.{b}.{c}"))?;
        glib::MainContext::default().block_on(lists.ahead(&names))?;
        return Ok(());
    }
    let namespace = env::var("MELLOW_WINDOWS")?;
    let mode = env::var("MELLOW_MODE")?;
    let protocol = mellow_surface::webkit_protocol();
    let dedicated = mode == format!("{protocol}-private");
    let files = mode == format!("{protocol}-files");
    ensure!(
        namespace.len() == 48
            && namespace.bytes().all(|c| c.is_ascii_alphanumeric())
            && (files || dedicated || mode == protocol)
            && env::var("WAYLAND_DISPLAY")? == "wayland-0"
            && env::var("GDK_BACKEND")? == "wayland"
            && env::var_os("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS").is_none(),
        "Missing private WebKit display."
    );
    // WebKit bug 331962. In 2.54.6 GStreamer suspends newly created
    // muted streams before the first frame and never resumes them.
    // Scope the workaround to that runtime, including the web processes
    // it spawns. Exec preserves both pipes without modifying the process
    // environment in place after shared library initialization.
    const ALLOW_PLAYBACK: &str = "WEBKIT_GST_ALLOW_PLAYBACK_OF_INVISIBLE_VIDEOS";
    // Legacy playbin can also stay in PAUSED at the first keyframe
    // after receiving a complete VP9 download. Use the same pipeline
    // as Media Source Extensions for progressive playback here.
    const PLAYBIN: &str = "WEBKIT_GST_USE_PLAYBIN3";
    if (a, b, c) == (2, 54, 6)
        && (env::var(ALLOW_PLAYBACK).as_deref() != Ok("1")
            || env::var(PLAYBIN).as_deref() != Ok("1"))
    {
        use std::{os::unix::process::CommandExt, process::Command};
        return Err(Command::new("/proc/self/exe")
            .env(ALLOW_PLAYBACK, "1")
            .env(PLAYBIN, "1")
            .exec()
            .into());
    }
    let saved = env::var_os("MELLOW_SITES").map(PathBuf::from);
    gtk::init()?;
    // Mellow already applies the real output scale to each view. Avoid
    // deriving another zoom factor from the private Wayland monitor.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_xft_dpi(96 * 1024);
    }
    follow(ColorScheme::from_env().unwrap_or_default());
    let (send, receive) = async_channel::bounded(256);
    thread::Builder::new()
        .name("webkit-reader".into())
        .spawn(move || {
            let mut input = mellow_surface::forms::Reader::new(io::stdin().lock());
            while let Ok(command) = Incoming::read(&mut input, ProfileCommand::read) {
                let done = matches!(command, Incoming::Ordinary(ProfileCommand::Shutdown));
                if send.send_blocking(command).is_err() || done {
                    break;
                }
            }
        })?;
    glib::MainContext::default().block_on(async {
        let targets = Rc::new(RefCell::new(
            BTreeMap::<ViewId, Rc<download::Transfers>>::new(),
        ));
        let timer = targets.clone();
        let heartbeat = glib::timeout_add_local(Duration::from_secs(1), move || {
            let views: Vec<_> = timer.borrow().values().cloned().collect();
            for view in views {
                view.expire();
            }
            if ProfileReply::heartbeat(&mut io::stdout().lock()).is_err() {
                std::process::exit(1);
            }
            glib::ControlFlow::Continue
        });
        let network = session::open(saved.as_deref(), dedicated)?;
        let gate = rules::Gate::open(&format!("{a}.{b}.{c}")).unwrap_or_else(refuse);
        ProfileReply::heartbeat(&mut io::stdout().lock())?;
        let mut pages = BTreeMap::new();
        // Opened without usable rules for their Space. They have no page.
        let mut shut = BTreeSet::new();
        // download-started belongs to the whole network session. WebKit
        // does not always emit a response decision for an HTML download.
        let views = targets.clone();
        network.connect_download_started(move |_, download| {
            let target = download.web_view().and_then(|web| {
                views
                    .borrow()
                    .values()
                    .find(|view| view.owns(&web))
                    .cloned()
            });
            if let Some(view) = target {
                view.start(download);
            } else {
                download.connect_decide_destination(|_, _| true);
                download.cancel();
            }
        });
        let mut last_id = None;
        while let Ok(command) = receive.recv().await {
            let command = match command {
                Incoming::Forms(Some(id), command) => {
                    if !shut.contains(&id) {
                        let page: &Page = pages.get(&id).context("Unknown WebKit window.")?;
                        page.forms(command);
                    }
                    continue;
                }
                Incoming::Forms(None, _) => break,
                Incoming::Ordinary(command) => command,
            };
            match command {
                ProfileCommand::Rules(update) => {
                    if let Err(error) = gate.update(None, update).await {
                        if gate.current(None).is_none() {
                            return refuse(error);
                        }
                        eprintln!("WebKit kept its blocking rules. {error:#}");
                    }
                }
                ProfileCommand::RulesFor { space, update } => {
                    // Without rules, only the views of this Space stay shut.
                    if let Err(error) = gate.update(Some(space), update).await {
                        eprintln!("WebKit couldn't use the new rules of one Space. {error:#}");
                    }
                }
                ProfileCommand::DropSpace(space) => {
                    gate.forget(Some(space));
                    let closed: Vec<_> = pages
                        .extract_if(.., |_, page: &mut Page| page.space() == Some(space))
                        .map(|(id, _)| id)
                        .collect();
                    for id in closed {
                        targets.borrow_mut().remove(&id);
                        Output(id).write(None);
                    }
                }
                ProfileCommand::Prepare(id) => {
                    ready(&gate);
                    Output(id).write(Some(Packet::Prepared));
                }
                ProfileCommand::Open {
                    id,
                    size,
                    url,
                    filtering,
                    space,
                    ..
                } => {
                    ready(&gate);
                    ensure!(
                        Some(id) > last_id && pages.len() < 32 && (!dedicated || last_id.is_none()),
                        "Invalid WebKit window."
                    );
                    last_id = Some(id);
                    let out = Output(id);
                    if gate.current(space).is_none() {
                        out.send(WebEvent::Failure {
                            url,
                            code: RULES_UNUSABLE,
                        });
                        // There is no page, so the view closes at once.
                        out.write(None);
                        shut.insert(id);
                        continue;
                    }
                    let view = {
                        let blocking = filtering::Blocking {
                            gate: gate.clone(),
                            key: space,
                            choice: filtering,
                        };
                        Page::new(&namespace, out, &network, blocking, size, files)?
                    };
                    out.send(WebEvent::Version(format!("{a}.{b}.{c}")));
                    targets.borrow_mut().insert(id, view.transfers.clone());
                    view.load(&url);
                    pages.insert(id, view);
                }
                ProfileCommand::ColorScheme(scheme) => follow(scheme),
                ProfileCommand::Send {
                    id,
                    command: Control::Close,
                } => {
                    targets.borrow_mut().remove(&id);
                    // A view that never opened has reported its end already.
                    if !shut.remove(&id) {
                        pages.remove(&id).context("Unknown WebKit window.")?;
                        Output(id).write(None);
                    }
                }
                ProfileCommand::Send { id, .. } | ProfileCommand::SettleInput(id)
                    if shut.contains(&id) => {}
                ProfileCommand::Send { id, command } => {
                    let pane = pages.get_mut(&id).context("Unknown WebKit window.")?;
                    pane.handle(command).await;
                }
                ProfileCommand::SettleInput(id) => {
                    let pane = pages.get(&id).context("Unknown WebKit window.")?;
                    pane.settle_native().await;
                }
                ProfileCommand::Shutdown => break,
            }
            // Yield between batches even if the command pipe is always ready.
            if receive.len() > 64 {
                glib::timeout_future(Duration::ZERO).await;
            }
        }
        heartbeat.remove();
        if saved.is_some() && last_id.is_some() {
            CLOSING.set(true);
            targets.borrow_mut().clear();
            pages.clear();
            session::finish_writes(&network).await;
        }
        Ok(())
    })
}
