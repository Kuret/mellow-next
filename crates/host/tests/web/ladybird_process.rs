//! Only the offline, single-threaded Ladybird harness can run this test.
//! Check the exact renderer of a known view before stopping its parent.
use super::*;
use anyhow::Context;
use rustix::process::{self, Pid, PidfdFlags, Signal};
use std::{fs, os::fd::OwnedFd};

fn field<'a>(status: &'a str, name: &str) -> Result<&'a str> {
    status
        .lines()
        .find_map(|line| line.strip_prefix(name).map(str::trim))
        .context("Missing process field")
}

struct Paused {
    home: std::path::PathBuf,
    processes: Vec<std::path::PathBuf>,
}

struct Observed {
    home: std::path::PathBuf,
    parent: String,
    renderer: String,
    helper: OwnedFd,
    view: OwnedFd,
}

fn observe(name: &str) -> Result<Observed> {
    ensure!(std::process::id() == 2 && fs::read_to_string("/proc/1/comm")?.trim() == "bwrap");
    let homes = env::temp_dir().join(format!("mellow-next-{}", process::geteuid().as_raw()));
    let mut markers = fs::read_dir(homes)?.filter_map(|entry| {
        let home = entry.ok()?.path();
        let marker = fs::read_to_string(home.join(name)).ok()?;
        Some((home, marker))
    });
    let (home, marker) = markers.next().context("Missing test observer")?;
    ensure!(markers.next().is_none());
    let (parent, renderer) = marker
        .split_once(' ')
        .context("Incomplete process record")?;
    let hub = Pid::from_raw(parent.parse()?).context("Invalid test helper")?;
    let page = Pid::from_raw(renderer.parse()?).context("Invalid test renderer")?;
    ensure!(hub.as_raw_nonzero().get() > 2 && page.as_raw_nonzero().get() > 2 && page != hub);
    let helper = process::pidfd_open(hub, PidfdFlags::empty())?;
    let view = process::pidfd_open(page, PidfdFlags::empty())?;
    ensure!(process::getpgid(Some(hub))? == hub && process::getpgid(Some(page))? == page);
    let app = fs::read_to_string(format!("/proc/{parent}/status"))?;
    ensure!(field(&app, "PPid:")? == "2");
    ensure!(
        fs::read_link(format!("/proc/{parent}/exe"))?
            == fs::canonicalize(env::var("MELLOW_LADYBIRD")?)?
    );
    ensure!(fs::read_link(format!("/proc/{parent}/cwd"))? == home);
    let content = fs::read_to_string(format!("/proc/{renderer}/status"))?;
    ensure!(field(&content, "PPid:")? == parent);
    ensure!(field(&content, "NoNewPrivs:")? == "1");
    ensure!(field(&content, "CapEff:")?.bytes().all(|v| v == b'0'));
    ensure!(field(&content, "Seccomp:")? == "2");
    let filters = |text: &str| -> Result<u32> { Ok(field(text, "Seccomp_filters:")?.parse()?) };
    ensure!(filters(&content)? > filters(&app)?);
    Ok(Observed {
        home,
        parent: parent.into(),
        renderer: renderer.into(),
        helper,
        view,
    })
}

fn observe_and_suspend() -> Result<Paused> {
    let Observed {
        home,
        parent,
        renderer,
        helper,
        view: _view,
    } = observe("profile-observer")?;
    process::pidfd_send_signal(helper, Signal::STOP)?;
    // Each child has its own process group. Check that the direct
    // children disappear with the helper when the grace period expires.
    // These are only reads inside the fresh PID namespace.
    let mut processes = vec![std::path::PathBuf::from(format!("/proc/{parent}"))];
    processes.extend(fs::read_dir("/proc")?.filter_map(|entry| {
        let path = entry.ok()?.path();
        path.file_name()?.to_str()?.parse::<u32>().ok()?;
        let raw = fs::read_to_string(path.join("status")).ok()?;
        (field(&raw, "PPid:").ok()? == parent).then_some(path)
    }));
    ensure!(processes.iter().any(|entry| entry.ends_with(&renderer)));
    Ok(Paused { home, processes })
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_lock_during_a_stalled_profile_preserves_the_last_save() -> Result<()> {
    ensure!(std::process::id() == 2);
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let open = |profile: &mut SiteData, path: &str| -> Result<Tab> {
        let host = launch(
            profile,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    {
        let mut seed = SiteData::restricted(Some(store.clone()));
        open(&mut seed, "write-saved")?.title("Ready cookie local page index cache worker")?;
    }
    let mut saved = SiteData::restricted(Some(store.clone()));
    let mut observe = open(&mut saved, "observe")?;
    let expected = "Ready cookie local - index cache worker";
    observe.address(&format!("{}/observe", site.origin), true)?;
    observe.title(expected)?;
    let paused = observe_and_suspend()?;
    assert!(store.erase().is_err());
    let mut other = SiteData::default();
    let mut sibling = open(&mut other, "read-state")?;
    sibling.title("Ready guest - - - - -")?;
    // The title can arrive before layout has applied HTML autofocus.
    // Exercise the first visible frame without an arbitrary delay.
    sibling.painted([0xd0, 0x70, 0x14, 0xff])?;
    let closing = saved.retire();
    // The host can still be retained by the asynchronous cleanup task.
    // No frame or queued page event may be visible once retire returns.
    assert!(observe.host.take_surface().is_none());
    assert!(observe.host.events().is_empty());
    assert!(observe.host.error().is_some());
    let cleanup = thread::spawn(move || drop(closing));
    sibling.host.web(A::Focus(true));
    sibling.host.web(A::Text("safe".into()));
    sibling.title("Typed safe")?;
    let mut next = SiteData::restricted(Some(store.clone()));
    // Immediately reopen the same profile. The supervisor must wait
    // for the original writer to stop before starting a replacement.
    open(&mut next, "read-state")?.title(expected)?;
    cleanup.join().expect("Closing the stopped test helper");
    assert!(!paused.home.exists());
    for path in paused.processes {
        assert!(
            !path.try_exists()?,
            "A test process remained after closing {}",
            path.display()
        );
    }
    assert!(observe.host.error().is_some());
    drop(next.retire());
    store.erase()?;
    Ok(())
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_losing_the_reply_pipe_flushes_the_saved_cookie() -> Result<()> {
    use mellow_surface::{Packet, ProfileCommand, ProfileReply, ViewId};
    use std::process::{Command, Stdio};

    ensure!(std::process::id() == 2 && fs::read_to_string("/proc/1/comm")?.trim() == "bwrap");
    let site = Site::new(String::new())?;
    let dir = tempfile::tempdir()?;
    let home = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let lease = store.claim(mellow_sites::Engine::LadybirdLab)?;
    let size = Size::new(720, 460);
    let mut child = Command::new(env::var("MELLOW_LADYBIRD")?)
        .env_clear()
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("TMPDIR", home.path())
        .env("XDG_RUNTIME_DIR", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("MELLOW_MODE", "ladybird-profile-2")
        .env("MELLOW_SITES", lease.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap());
    ProfileCommand::Prepare(ViewId::MIN).write(&mut input)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        ensure!(Instant::now() < deadline);
        if let Some(reply) = ProfileReply::read(&mut replies)? {
            ensure!(reply.id == ViewId::MIN && matches!(reply.packet, Some(Packet::Prepared)));
            break;
        }
    }
    ProfileCommand::Open {
        id: ViewId::MIN,
        size,
        url: format!("{}/write-saved", site.origin),
        shield: true,
        filtering: None,
        linked: false,
    }
    .write(&mut input)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        ensure!(Instant::now() < deadline);
        let Some(reply) = ProfileReply::read(&mut replies)? else {
            continue;
        };
        if matches!(reply.packet, Some(Packet::Event(E::Title {title,..})) if title == "Ready cookie local page index cache worker")
        {
            break;
        }
    }
    // A close can drop the reader first. Force a write to the closed
    // pipe by keeping the command side open through the next heartbeat.
    drop(replies);
    let status = child.wait()?;
    drop(input);
    drop(lease);
    let mut saved = SiteData::restricted(Some(store));
    let host = launch(&mut saved, format!("{}/read-state", site.origin), size)?;
    Tab { host, seen: vec![] }
        .title("Ready cookie local - index cache worker")
        .with_context(|| format!("Previous helper exited with {status}"))?;
    assert_eq!(status.code(), Some(4));
    Ok(())
}

enum Interruption {
    Crash,
    Stall,
    CrashWhileStalled,
}

fn interrupt_blocker(failure: Interruption) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = Site::new(String::new())?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store.clone());
    let mut first = history_page(&mut profile, &format!("{}/write-filter", site.origin))?;
    first.title("blocked hidden marked")?;

    use blocker_stop::Response::{Hold, Serve};
    let mut control = false;
    let mut shutdown = None;
    let interrupted = blocker_stop::interrupt(
        first,
        |port| history_page(&mut profile, &format!("http://127.0.0.1:{port}/read-state")),
        |path| {
            Ok(match path {
                "/read-state" => Serve(
                    "text/html",
                    "<!doctype html><link rel=icon href=data:,><body><script src=/lighting-sample.js></script><script src=/ordinary.js></script>",
                ),
                "/ordinary.js" => {
                    control = true;
                    Serve(
                        "text/javascript",
                        "const f=document.createElement('iframe'); f.src='/pending'; document.body.append(f);",
                    )
                }
                "/pending" if control => Hold(
                    "<!doctype html><script src=/lighting-sample.js></script><script src=/after.js></script>",
                ),
                _ => bail!("Unexpected request before the extension stopped: {path}"),
            })
        },
        |_| {
            let observed = observe("extension-observer")?;
            let signal = match failure {
                Interruption::Crash => Signal::KILL,
                _ => Signal::STOP,
            };
            process::pidfd_send_signal(&observed.view, signal)?;
            if matches!(failure, Interruption::CrashWhileStalled) {
                // Release the response with the extension still
                // suspended. It cannot answer the next script check.
                shutdown = Some(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(110));
                    process::pidfd_send_signal(observed.view, Signal::KILL)
                }));
            }
            Ok(())
        },
    );
    if let Some(task) = shutdown {
        task.join().unwrap()?;
    }
    interrupted?;
    drop(profile.retire());
    history_page(
        &mut SiteData::saved(store.clone()),
        &format!("{}/read-filter", site.origin),
    )?
    .title("blocked hidden marked")?;
    store.erase()?;
    Ok(())
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_filter_crash() -> Result<()> {
    interrupt_blocker(Interruption::Crash)
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_filter_stall() -> Result<()> {
    interrupt_blocker(Interruption::Stall)
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_filter_pending() -> Result<()> {
    interrupt_blocker(Interruption::CrashWhileStalled)
}
fn incoming(origin: &mut test_origin::Origin, path: &str) -> Result<test_origin::Request> {
    let start = Instant::now();
    loop {
        if let Some(request) = origin.poll()? {
            if request.path == "/favicon.ico" {
                request.serve(
                    "image/svg+xml",
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#,
                )?;
                continue;
            }
            ensure!(
                request.path == path,
                "Unexpected test request {}",
                request.path
            );
            return Ok(request);
        }
        ensure!(start.elapsed() < Duration::from_secs(8), "Missing {path}");
        thread::sleep(Duration::from_millis(5));
    }
}

// Use the observed renderer's own home. Saved and temporary profiles use
// different download code paths in LibWebView. A page must never choose
// a path just because the shell did not present a native save dialog.
#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_file_requests() -> Result<()> {
    const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Actions</title>
      <style>body{margin:0;background:#1470d0}a,input,button{box-sizing:border-box;display:block;width:240px;height:50px}</style>
      <a href="/export" download="lake.txt">Export</a>
      <a href="/attachment">Attachment</a>
      <input type=file oncancel="document.title='Cancelled '+this.files.length"
                       onchange="document.title='Selected'">
      <a href="mellow-fixture:open" onclick="document.title='External link'">External link</a>
      <button onclick="document.title='Still here'">Check</button>"#;
    ensure!(std::process::id() == 2);
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    for mut profile in [SiteData::default(), SiteData::restricted(Some(store))] {
        let mut origin = test_origin::Origin::new()?;
        let url = format!("http://127.0.0.1:{}/observe", origin.port()?);
        let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
        let mut tab = Tab { host, seen: vec![] };
        incoming(&mut origin, "/observe")?.serve("text/html", PAGE)?;
        tab.title("Actions")?;
        tab.address(&url, true)?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        let observed = observe("profile-observer")?;
        let files = observed.home.join("Downloads");
        tab.click(25.);
        incoming(&mut origin, "/export")?.serve("application/octet-stream", "lake")?;
        tab.click(75.);
        incoming(&mut origin, "/attachment")?.serve(
            "text/plain\r\nContent-Disposition: attachment; filename=\"shore.txt\"",
            "shore",
        )?;
        tab.click(125.);
        tab.title("Cancelled 0")?;
        tab.click(175.);
        tab.title("External link")?;
        tab.click(225.);
        tab.title("Still here")?;
        // Keep the profile alive for at least one helper heartbeat after
        // both responses. Inspect before cleanup removes the temporary home.
        thread::sleep(Duration::from_millis(1100));
        ensure!(observed.home.join("profile-observer").is_file());
        tab.seen.extend(tab.host.events());
        ensure!(tab.host.error().is_none());
        assert!(
            !tab.seen.iter().any(|e| matches!(
                e,
                E::Open { .. }
                    | E::Address { .. }
                    | E::Download(_)
                    | E::Upload(_)
                    | E::Failure { .. }
            )),
            "{:?}",
            tab.seen
        );
        if files.try_exists()? {
            let names = fs::read_dir(files)?
                .map(|e| e.map(|e| e.file_name()))
                .collect::<std::io::Result<Vec<_>>>()?;
            assert!(names.is_empty(), "{names:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_downloads_wait_for_consent() -> Result<()> {
    use mellow_host::{DownloadCommand as Command, DownloadEvent as Event, DownloadFailure};
    use std::io::Read;

    ensure!(std::process::id() == 2);
    let mut profile = SiteData::default();
    let mut origin = test_origin::Origin::new()?;
    let mut other = test_origin::Origin::new()?;
    let site = format!("http://127.0.0.1:{}", origin.port()?);
    let size = Size::new(720, 460);
    let mut sentinel = Tab {
        host: launch(&mut profile, format!("{site}/observe"), size)?,
        seen: vec![],
    };
    incoming(&mut origin, "/observe")?.serve("text/html", "<title>Observer</title>")?;
    sentinel.title("Observer")?;
    sentinel.address(&format!("{site}/observe"), true)?;
    let observed = observe("profile-observer")?;
    let clean = || -> Result<()> {
        for path in ["transfers", "Downloads"] {
            let folder = observed.home.join(path);
            ensure!(
                !folder.try_exists()? || fs::read_dir(&folder)?.next().is_none(),
                "{path}"
            );
        }
        Ok(())
    };

    let url = format!("{site}/files");
    let mut tab = Tab {
        host: launch(&mut profile, url.clone(), size)?,
        seen: vec![],
    };
    let page = format!(
        r#"<!doctype html><meta charset=utf-8><title>Transfer</title>
        <style>body{{margin:0;background:#1470d0}}a{{display:block;width:240px;height:50px}}</style>
        <a href="/download" download="lake.txt">Export</a>
        <a href="http://127.0.0.1:{}/file-ticket">Other site</a>
        <a href="/file-ticket?again">Unexpected link</a>
        <a href="/file-ticket">Ticket</a>"#,
        other.port()?
    );
    incoming(&mut origin, "/files")?.serve("text/html", &page)?;
    tab.title("Transfer")?;
    tab.address(&url, true)?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(25.);
    incoming(&mut origin, "/download")?.serve("application/octet-stream", "old")?;
    let old = downloads::offer(&mut tab)?;
    thread::sleep(Duration::from_millis(180));
    clean()?;
    tab.host.freeze(true);
    assert!(!tab.host.download(Command::Accept(old.id)));
    tab.wait(|e| matches!(e, E::Download(Event::Failed {id, reason: DownloadFailure::Expired}) if *id == old.id))?;
    tab.host.freeze(false);
    assert!(!tab.host.download(Command::Accept(old.id)));
    clean()?;

    let attachment = "text/plain\r\nContent-Disposition: attachment; filename=\"lake.txt\"";
    tab.click(75.);
    incoming(&mut other, "/file-ticket")?.serve(attachment, "other origin")?;
    tab.wait(|e| *e == E::Refused)?;
    tab.click(125.);
    incoming(&mut origin, "/file-ticket?again")?.serve(attachment, "wrong target")?;
    tab.wait(|e| *e == E::Refused)?;
    tab.click(175.);
    incoming(&mut origin, "/file-ticket")?.serve(attachment, "one-use response")?;
    let next = downloads::offer(&mut tab)?;
    assert_eq!(next.url, format!("{site}/file-ticket"));
    assert_ne!(old.id, next.id);
    clean()?;
    assert!(tab.host.download(Command::Accept(next.id)));
    tab.wait(|e| matches!(e, E::Download(Event::Complete {id, received: 16}) if *id == next.id))?;
    let mut data = String::new();
    tab.host.take_download(next.id)?.read_to_string(&mut data)?;
    assert_eq!(data, "one-use response");
    assert!(tab.host.take_download(next.id).is_err());
    clean()?;
    // Neither endpoint serves requests while Mellow consumes the held
    // response. Detect a speculative second copy as well as a required one.
    for source in [&mut origin, &mut other] {
        while let Some(request) = source.poll()? {
            assert_eq!(request.path, "/favicon.ico");
        }
    }
    tab.seen.extend(tab.host.events());
    assert!(
        !tab.seen.iter().any(|e| matches!(
            e,
            E::Address { .. } | E::Open { .. } | E::Failure { .. } | E::Download(Event::Offer(_))
        )),
        "{:?}",
        tab.seen
    );
    Ok(())
}

#[test]
#[ignore = "Requires the private PID namespace of the offline Ladybird harness"]
fn ladybird_accessibility_tracks_one_control_in_the_visible_document() -> Result<()> {
    use mellow_surface::PageRole;
    const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Reader</title>
        <style>body{margin:0;background:#1470d0}button{display:block;width:240px;height:50px}</style>
        <h2>Summer</h2>
        <button id="submit" autofocus onclick="this.innerText='Confirm';document.title='Pressed '+ ++window.presses">Choose</button>
        <button id="test" onclick="document.title='Total '+window.presses">Count</button>
        <input type=text value=DoNotReadThis>
        <textarea>DoNotReadThis</textarea>
        <input type=password value=DoNotReadThis>
        <div contenteditable>DoNotReadThis<b>DoNotReadThis</b></div>
        <script>window.presses = 0;</script>"#;
    let mut origin = test_origin::Origin::new()?;
    let url = format!("http://127.0.0.1:{}/reader", origin.port()?);
    let mut profile = SiteData::default();
    let mut tab = Tab {
        host: launch(&mut profile, url.clone(), Size::new(720, 460))?,
        seen: vec![],
    };
    incoming(&mut origin, "/reader")?.serve("text/html", PAGE)?;
    tab.title("Reader")?;
    tab.address(&url, true)?;
    tab.host.web(A::Focus(true));
    let read = |tab: &mut Tab, generation, label: &str| -> Result<_> {
        let ids = std::cell::Cell::new(None);
        tab.wait(|e| {
            let E::Accessibility(doc) = e else {
                return false;
            };
            if doc.generation != generation {
                return false;
            }
            assert!(
                doc.nodes.iter().all(|n| !n.label.contains("DoNotReadThis")),
                "{doc:?}"
            );
            let key = |role, label| {
                doc.nodes
                    .iter()
                    .find(|n| n.role == role && n.label == label)
            };
            if let (Some(heading), Some(button)) = (
                key(PageRole::Heading, "Summer"),
                key(PageRole::Button, label),
            ) && button.can_activate()
            {
                ids.set(Some((heading.id, button.id)));
                true
            } else {
                false
            }
        })?;
        Ok(ids.get().unwrap())
    };
    let press = |generation, id| A::Assist {
        generation,
        id,
        activate: true,
    };
    tab.host.web(A::Accessibility(30));
    let (heading, first) = read(&mut tab, 30, "Choose")?;
    tab.host.web(press(30, first));
    tab.title("Pressed 1")?;
    let (same, confirm) = read(&mut tab, 30, "Confirm")?;
    assert_eq!(heading, same);
    assert_ne!(first, confirm);
    tab.host.web(press(30, first));
    tab.host.freeze(true);
    tab.host.web(press(30, confirm));
    tab.host.freeze(false);
    tab.host.web(A::Accessibility(31));
    let (_, current) = read(&mut tab, 31, "Confirm")?;
    tab.host.web(press(30, current));
    tab.host.web(press(31, current));
    tab.title("Pressed 2")?;
    tab.key(9);
    let (_, count) = read(&mut tab, 31, "Count")?;
    tab.host.web(press(31, current));
    tab.host.web(press(31, count));
    tab.title("Total 2")
}
