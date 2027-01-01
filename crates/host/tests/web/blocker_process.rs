//! Kill the extension's renderer and expect its tabs to stop. Run this alone.
//! It looks for the only Chromium below this test process. Linux renderers
//! hide their command line behind a zygote. `blocker_exit` covers those.
use super::*;
use mellow_host::SiteData;
use rustix::process::{Pid, Signal, kill_process};

fn tab(owner: &mut SiteData, url: &str, size: Size) -> Result<Tab> {
    let host = owner.chromium_ubo(env::var("MELLOW_CEF_UBO")?.into(), url.into(), size)?;
    Ok(Tab { host, seen: vec![] })
}

/// Chromium marks the renderer of an extension on its command line. The page
/// renderers are its siblings, so this never picks one of those.
fn extension_process() -> Result<Pid> {
    let listing = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()?;
    let listing = String::from_utf8_lossy(&listing.stdout);
    let rows: Vec<(i32, i32, &str)> = listing
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(' ')?;
            let (parent, command) = rest.trim_start().split_once(' ')?;
            Some((pid.parse().ok()?, parent.parse().ok()?, command))
        })
        .collect();
    let mut ours = vec![std::process::id() as i32];
    let mut found = vec![];
    while let Some(parent) = ours.pop() {
        for &(pid, _, command) in rows.iter().filter(|row| row.1 == parent) {
            ours.push(pid);
            if command.contains("--extension-process") {
                found.push(pid);
            }
        }
    }
    ensure!(found.len() == 1, "Extension processes {found:?}");
    Ok(Pid::from_raw(found[0]).unwrap())
}

#[test]
#[ignore = "runs alone with a separate CEF build with uBlock Origin"]
fn every_tab_stops() -> Result<()> {
    let site = Site::new(String::new())?;
    let origin = site.origin.replace("127.0.0.1", "rules.localhost");
    let url = format!("{origin}/protection");
    let size = Size::new(720, 460);
    let mut profile = SiteData::default();
    let mut first = tab(&mut profile, &url, size)?;
    first.title("blocked hidden")?;
    let second = tab(&mut profile, &url, size)?;
    kill_process(extension_process()?, Signal::KILL)?;
    let start = Instant::now();
    while first.host.error().is_none() || second.host.error().is_none() {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "A tab outlived uBlock Origin."
        );
        thread::sleep(Duration::from_millis(5));
    }
    // A retry starts a new helper, which has to pass the check again.
    tab(&mut profile, &url, size)?.title("blocked hidden")
}
