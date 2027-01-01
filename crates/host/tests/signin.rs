//! Run only under scripts/test-signin.py. No profile or connector path from the environment.
#[path = "signin/account.rs"]
mod account;
#[path = "signin/adapter.rs"]
mod adapter;
use anyhow::{Result, ensure};
use mellow_host::{Host, Size, WebAction, WebEvent};
use mellow_probe::signin::{Case, LOGIN, OTHER, SIBLING};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn isolated() -> Result<()> {
    ensure!(std::env::current_exe()? == Path::new("/signin"));
    ensure!(std::fs::read_to_string("/proc/sys/kernel/hostname")?.trim() == "signin");
    ensure!(std::env::var("HOME")? == "/tmp/home");
    Ok(())
}

fn chromium(url: &str) -> Result<Box<dyn Host>> {
    isolated()?;
    let host = mellow_host::browse(
        "/cef/mellowcef".into(),
        url.into(),
        Size::new(720, 460),
        true,
    )?;
    host.web(WebAction::Focus(true));
    Ok(host)
}

fn wait_title(host: &dyn Host, expected: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        for event in host.events() {
            if matches!(event, WebEvent::Title { ref title, .. } if title == expected) {
                return Ok(());
            }
        }
        ensure!(host.error().is_none(), "engine stopped");
        ensure!(start.elapsed() < Duration::from_secs(12), "fixture timeout");
        thread::sleep(Duration::from_millis(8));
    }
}

#[test]
#[ignore = "scripts/test-signin.py tls"]
fn chromium_tls() -> Result<()> {
    let host = chromium(&Case::Basic.url(LOGIN))?;
    wait_title(host.as_ref(), "ready")?;
    for origin in [SIBLING, OTHER] {
        host.web(WebAction::Load(Case::Basic.url(origin)));
        wait_title(host.as_ref(), "ready")?;
    }
    Ok(())
}
