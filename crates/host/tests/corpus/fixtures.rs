//! Every fixture page in every engine, without rules and with them.
use crate::engines::{Engine, Setup};
use anyhow::{Context, Result, ensure};
use mellow_host::{Button, Host, Input, WebAction, WebEvent};
use mellow_probe::blocking::{FIXTURES, Fixture, Limits, Site, Visit};
use std::{
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(20);

/// Report new tabs to the site, which counts them as the popup's request.
fn drain(site: &Site, visit: &Visit, host: &dyn Host) -> Option<String> {
    for event in host.events() {
        if let WebEvent::Open { url, .. } = event {
            site.opened(visit, &url);
        }
    }
    drop(host.take_frame());
    host.error()
}

fn click(host: &mut dyn Host) {
    host.web(WebAction::Focus(true));
    host.send(Input::Motion(200., 200.));
    for down in [true, false] {
        host.web(WebAction::Click {
            button: Button::Left,
            down,
            count: 1,
            modifiers: 0,
        });
        thread::sleep(Duration::from_millis(40));
    }
}

/// Click if the fixture needs it, and wait until the page has reported.
pub fn finish(site: &Site, visit: &Visit, host: &mut dyn Host) -> Result<()> {
    for _ in 0..visit.fixture.clicks {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            drain(site, visit, host);
            thread::sleep(Duration::from_millis(20));
        }
        click(host);
    }
    site.wait(visit, LIMIT, || drain(site, visit, host))
}

fn plain(engine: Engine, fixture: &'static Fixture) -> Result<()> {
    let site = Site::shared();
    let visit = site.open(fixture.name);
    let mut host = engine.plain(visit.url.clone())?;
    if fixture.holds {
        site.holding(&visit, LIMIT)?;
        site.release(&visit);
    }
    finish(site, &visit, &mut *host)?;
    site.check(&visit, false, &Limits::none())
}

fn filtered(engine: Engine, fixture: &'static Fixture) -> Result<()> {
    let site = Site::shared();
    let limits = engine.limits();
    let visit = site.open(fixture.name);
    let lists = match fixture.name {
        "update-next" => site.updated_lists(),
        _ => site.lists(),
    };
    let mut page = engine.filtered(&lists, Setup::default(), visit.url.clone())?;
    if fixture.holds {
        // This document started under the old rules and must keep them.
        site.holding(&visit, LIMIT)?;
        (page.update)(&site.updated_lists())?;
        site.release(&visit);
    }
    if fixture.name == "stop" {
        let start = Instant::now();
        let stopped = || {
            page.host
                .events()
                .into_iter()
                .any(|event| matches!(event, WebEvent::Stopped { url } if url == visit.url))
        };
        while !stopped() {
            ensure!(start.elapsed() < LIMIT, "no Stopped event");
            thread::sleep(Duration::from_millis(20));
        }
        return site.check(&visit, true, &limits);
    }
    finish(site, &visit, &mut *page.host)?;
    site.check(&visit, true, &limits)?;
    if fixture.holds {
        // The next document in the same helper has the new rules.
        let next = site.open("update-next");
        let mut host = (page.open)(next.url.clone())?;
        finish(site, &next, &mut *host)?;
        site.check(&next, true, &limits)?;
    }
    if fixture.name.starts_with("switch") {
        drop(page);
        let visit = site.open(fixture.name);
        let off = Setup { switched_off: true };
        let mut page = engine.filtered(&lists, off, visit.url.clone())?;
        finish(site, &visit, &mut *page.host)?;
        site.check(&visit, false, &limits).context("switched off")?;
    }
    Ok(())
}

/// Two pages at a time. More than two engines need the machine-wide lock.
fn all(run: impl Fn(&'static Fixture) -> Result<()> + Sync) -> Result<()> {
    let only = std::env::var("FIXTURE").ok();
    let chosen: Vec<_> = FIXTURES
        .iter()
        .filter(|f| only.as_deref().is_none_or(|name| f.name == name))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(fixture) = chosen.get(i) else { return };
                    let start = Instant::now();
                    let result = run(fixture);
                    let word = if result.is_ok() { "ok" } else { "FAILED" };
                    eprintln!("{word} {} {:?}", fixture.name, start.elapsed());
                    if let Err(error) = result {
                        failures.lock().unwrap().push(format!("{error:#}"));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    ensure!(failures.is_empty(), "\n{}", failures.join("\n"));
    ensure!(!chosen.is_empty(), "no fixture has this name");
    Ok(())
}

macro_rules! engine {
    ($name:ident, $engine:expr, $needs:literal) => {
        mod $name {
            use super::*;

            #[test]
            #[ignore = $needs]
            fn without_rules() -> Result<()> {
                all(|fixture| plain($engine, fixture))
            }

            #[test]
            #[ignore = $needs]
            fn with_rules() -> Result<()> {
                all(|fixture| filtered($engine, fixture))
            }
        }
    };
}

engine!(chromium, Engine::Chromium, "needs MELLOW_CEF_OSR");
engine!(gecko, Engine::Gecko, "needs MELLOW_GECKO");
engine!(webkit, Engine::WebKit, "needs MELLOW_WEBKIT");
engine!(ladybird, Engine::Ladybird, "needs MELLOW_LADYBIRD_BROWSER");
