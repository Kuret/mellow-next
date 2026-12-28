//! Standalone Chromium failure test in a fresh PID and network namespace.
//! The observer example reports the extension renderer that passed startup.
//! Never select a process just by name or by a PID from a previous launch.
use super::*;
use anyhow::Context;
use mellow_host::SiteData;
use rustix::process::{self, Pid, PidfdFlags, Signal};
use std::fs;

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

    use blocker_stop::Response::{Hold, Serve};
    const HTML: &str = "<!doctype html><link rel=icon href=data:,><script src=/ads/cbr.js></script><script src=/ordinary.js></script>";
    let mut control = false;
    blocker_stop::interrupt(
        first,
        |port| open(owner, format!("http://rules.localhost:{port}/control")),
        |path| {
            Ok(match path {
                "/control" => Serve("text/html", HTML),
                "/ordinary.js" => {
                    control = true;
                    Serve("text/javascript", "location.assign('/pending');")
                }
                "/pending" if control => Hold(HTML),
                _ => bail!("Unexpected request before the extension stopped: {path}"),
            })
        },
        |first| stop_extension(reload, first),
    )?;
    // A user retry on this same profile must run the readiness check again.
    open(owner, url)?
        .title("blocked hidden")
        .context("Retry after stopping the blocker")?;
    Ok(())
}
