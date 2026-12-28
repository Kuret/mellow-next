//! Only the offline, single-threaded Ladybird harness can run this test.
//! Check the exact renderer of a known view before stopping its parent.
use super::*;
use anyhow::Context;
use rustix::process::{self, Pid, PidfdFlags, Signal};
use std::fs;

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

fn observe_and_suspend() -> Result<Paused> {
    ensure!(std::process::id() == 2 && fs::read_to_string("/proc/1/comm")?.trim() == "bwrap");
    let homes = env::temp_dir().join(format!("mellow-next-{}", process::geteuid().as_raw()));
    let mut markers = fs::read_dir(homes)?.filter_map(|entry| {
        let home = entry.ok()?.path();
        let marker = fs::read_to_string(home.join("profile-observer")).ok()?;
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
    let _view = process::pidfd_open(page, PidfdFlags::empty())?;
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
    ensure!(processes.iter().any(|entry| entry.ends_with(renderer)));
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
