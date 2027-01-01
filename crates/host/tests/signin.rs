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

fn launch(url: &str) -> Result<Box<dyn Host>> {
    isolated()?;
    let size = Size::new(720, 460);
    let host = if Path::new("/gecko/firefox").exists() {
        mellow_host::browse_gecko("/gecko/firefox".into(), url.into(), size)?
    } else if Path::new("/webkit/mellow-webkit").exists() {
        #[cfg(target_os = "linux")]
        {
            mellow_host::browse_webkit("/webkit/mellow-webkit".into(), url.into(), size)?
        }
        #[cfg(not(target_os = "linux"))]
        anyhow::bail!("unsupported test platform")
    } else {
        mellow_host::browse("/cef/mellowcef".into(), url.into(), size, true)?
    };
    host.web(WebAction::Focus(true));
    Ok(host)
}

fn wait_title(host: &dyn Host, expected: &str) -> Result<()> {
    let start = Instant::now();
    let mut last = String::new();
    loop {
        let mut found = false;
        for event in host.events() {
            let ordinary = serde_json::to_string(&event)?;
            ensure!(
                ["fixture-user", "fixture-password", "fixture-seed"]
                    .iter()
                    .all(|canary| !ordinary.contains(canary)),
                "private value in ordinary event"
            );
            if let WebEvent::Failure { code, .. } = event {
                anyhow::bail!("fixture navigation failed ({code})");
            }
            if let WebEvent::Title { title, .. } = event {
                found |= title == expected;
                last = title;
            }
        }
        if found {
            return Ok(());
        }
        ensure!(host.error().is_none(), "engine stopped");
        ensure!(
            start.elapsed() < Duration::from_secs(45),
            "fixture timeout, expected {expected:?} after {last:?}"
        );
        thread::sleep(Duration::from_millis(8));
    }
}

#[test]
#[ignore = "scripts/test-signin.py tls"]
fn fixture_tls() -> Result<()> {
    let host = launch(&Case::Basic.url(LOGIN))?;
    wait_title(host.as_ref(), "ready")?;
    for origin in [SIBLING, OTHER] {
        host.web(WebAction::Load(Case::Basic.url(origin)));
        wait_title(host.as_ref(), "ready")?;
    }
    Ok(())
}
