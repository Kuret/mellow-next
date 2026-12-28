//! Standalone Chromium failure test in a fresh PID and network namespace.
//! The observer example reports the extension renderer that passed startup.
//! Never select a process just by name or by a PID from a previous launch.
use super::*;
use anyhow::Context;
use mellow_host::SiteData;
use rustix::process::{self, Pid, PidfdFlags, Signal};
use std::{fs, io::Read};

fn stop_extension(reload: bool, tab: &mut Tab) -> Result<()> {
    ensure!(process::getpid().as_raw_nonzero().get() == 2);
    ensure!(env::var("MELLOW_ISOLATED_CHECK")? == "1");
    let homes = env::temp_dir().join(format!("mellow-next-{}", process::geteuid().as_raw()));
    let mut files = fs::read_dir(&homes)?.filter_map(|e| {
        let home = e.ok()?.path();
        let marker = fs::read_to_string(home.join("observed")).ok()?;
        Some((home, marker))
    });
    let (home, marker) = files
        .next()
        .expect("the observer reported the verified renderer");
    ensure!(files.next().is_none());
    let (parent, pid) = marker.split_once(' ').unwrap();
    let pid = Pid::from_raw(pid.parse()?).unwrap();
    let group = Pid::from_raw(parent.parse()?).unwrap();
    ensure!(pid != group && group.as_raw_nonzero().get() > 2);
    let child = process::pidfd_open(pid, PidfdFlags::empty())?;
    ensure!(process::getpgid(Some(pid))? == group);
    let status = fs::read_to_string(format!("/proc/{parent}/status"))?;
    ensure!(status.lines().any(|line| line == "PPid:\t2"));
    if reload {
        use mellow_host::BlockerPanel::Dashboard;
        tab.host.web(A::Blocker(Dashboard));
        tab.wait(|e| {
            matches!(
                e,
                E::Protection {
                    panel: Dashboard,
                    ..
                }
            )
        })?;
        tab.paint(|f| {
            f.pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] < 180)
                .count()
                > 1500
        })?;
        let issued = homes.join(format!("reload-{parent}"));
        ensure!(!issued.exists());
        fs::write(home.join("reload"), [])?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while tab.host.error().is_none() {
            ensure!(
                Instant::now() < deadline,
                "The helper kept running after the dashboard requested a reload."
            );
            thread::sleep(Duration::from_millis(3));
        }
        ensure!(fs::read(&issued)? == b"sent");
        fs::remove_file(issued)?;
    } else {
        process::pidfd_send_signal(child, Signal::KILL)?;
    }
    Ok(())
}

#[test]
#[ignore = "runs alone inside the private extension fixture"]
fn temporary() -> Result<()> {
    check(&mut SiteData::default(), false)
}

#[test]
#[ignore = "runs alone inside the private extension fixture"]
fn saved() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    check(&mut SiteData::saved(store.clone()), false)?;
    store.erase()?;
    Ok(())
}

#[test]
#[ignore = "runs alone inside the private extension fixture"]
fn reload_from_dashboard() -> Result<()> {
    check(&mut SiteData::default(), true)
}

#[test]
#[ignore = "runs alone inside the private extension fixture"]
fn reload_saved_from_dashboard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4())?;
    check(&mut SiteData::saved(store.clone()), true)?;
    store.erase()?;
    Ok(())
}

fn check(owner: &mut SiteData, reload: bool) -> Result<()> {
    let origin = Site::new(String::new())?;
    let url = format!(
        "{}/protection",
        origin.origin.replace("127.0.0.1", "rules.localhost")
    );
    let open = |profile: &mut SiteData, page: String| -> Result<Tab> {
        Ok(Tab {
            host: profile.chromium_ubo(
                env::var("MELLOW_CEF_UBO")?.into(),
                page,
                Size::new(720, 460),
            )?,
            seen: vec![],
        })
    };
    let mut first = open(owner, url.clone())?;
    first.title("blocked hidden")?;

    // Hold a second response until the extension is gone. Requests already
    // sent cannot be retracted. New ad requests must not reach the server.
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let address = format!("http://rules.localhost:{}", server.local_addr()?.port());
    let loading = open(owner, format!("{address}/control"))?;
    let mut control = false;
    const HTML: &str = "<!doctype html><link rel=icon href=data:,><script src=/ads/cbr.js></script><script src=/ordinary.js></script>";
    let start = Instant::now();
    let mut connections = Vec::new();
    let mut stopped = None;
    loop {
        while let Ok((stream, _)) = server.accept() {
            stream.set_nonblocking(true)?;
            connections.push(stream);
        }
        let mut i = 0;
        while i < connections.len() {
            let mut buf = [0; 8192];
            match connections[i].peek(&mut buf) {
                Ok(0) => {}
                Ok(n) if buf[..n].ends_with(b"\r\n\r\n") => {
                    let stream = &mut connections[i];
                    stream.read_exact(&mut buf[..n])?;
                    let path = std::str::from_utf8(&buf[..n])?
                        .split_whitespace()
                        .nth(1)
                        .unwrap();
                    ensure!(
                        stopped.is_none(),
                        "Follow-up request reached the server after uBO stopped: {path}"
                    );
                    let (mime, body) = match path {
                        "/control" => ("text/html", HTML),
                        "/ordinary.js" => {
                            control = true;
                            ("text/javascript", "location.assign('/pending');")
                        }
                        "/pending" if control => {
                            stop_extension(reload, &mut first)?;
                            stopped = Some(Instant::now());
                            thread::sleep(Duration::from_millis(15));
                            ("text/html", HTML)
                        }
                        _ => bail!("Unexpected request before the extension stopped: {path}"),
                    };
                    let result = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if stopped.is_none() {
                        result?;
                    }
                }
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => {}
                _ => {
                    i += 1;
                    continue;
                }
            }
            connections.swap_remove(i);
        }
        if first.host.error().is_some()
            && loading.host.error().is_some()
            && stopped.is_some_and(|t| t.elapsed() > Duration::from_millis(300))
        {
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "Expected both views to stop"
        );
        thread::sleep(Duration::from_millis(3));
    }
    // A user retry on this same profile must run the readiness check again.
    open(owner, url)?
        .title("blocked hidden")
        .context("Retry after stopping the blocker")?;
    Ok(())
}
