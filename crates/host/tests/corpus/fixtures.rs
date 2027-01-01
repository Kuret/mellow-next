//! Every fixture page in every engine, without rules and with them.
use crate::engines::{Engine, Rules, Running};
use anyhow::{Context, Result, bail, ensure};
use mellow_host::{Button, Host, Input, WebAction, WebEvent};
use mellow_probe::blocking::{FIXTURES, Fixture, Limits, Role, Site, Visit, core::Source};
use mellow_surface::{Overlay, SiteRule};
use std::{
    thread,
    time::{Duration, Instant},
};

/// Until the engine asks for the page, and from then until it has reported.
const START: Duration = Duration::from_secs(30);
const LIMIT: Duration = Duration::from_secs(30);
/// How long an event of the helper may take after the page has reported.
const EVENTS: Duration = Duration::from_secs(3);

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

/// Wait for a note that the page leaves for the test, apart from its parts.
fn noted(site: &Site, visit: &Visit, host: &dyn Host, note: &str, value: &str) -> Result<()> {
    let start = Instant::now();
    while site.notes(visit).get(note).is_none_or(|v| v != value) {
        if let Some(error) = drain(site, visit, host) {
            bail!("{}: {error}", visit.fixture.name);
        }
        ensure!(
            start.elapsed() < LIMIT,
            "{}: no {note} {value}",
            visit.fixture.name
        );
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Click if the fixture needs it, and wait until the page has reported.
pub fn finish(
    site: &Site,
    visit: &Visit,
    host: &mut dyn Host,
    filtering: bool,
    limits: &Limits,
) -> Result<()> {
    site.requested(visit, START, || drain(site, visit, host))?;
    if visit.fixture.clicks > 0 {
        noted(site, visit, host, "ready", "yes")?;
    }
    for click_number in 1..=visit.fixture.clicks {
        click(host);
        noted(site, visit, host, "clicked", &click_number.to_string())?;
    }
    site.wait(visit, LIMIT, || drain(site, visit, host))?;
    // The page reports before the helper does. Nothing else would read an
    // event that follows, such as the tab that the last click opens.
    let start = Instant::now();
    loop {
        if let Some(error) = drain(site, visit, host) {
            bail!("{}: {error}", visit.fixture.name);
        }
        if !site.missing(visit, filtering, limits) || start.elapsed() > EVENTS {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn rules<'a>(sources: &'a [Source<'a>]) -> Rules<'a> {
    Rules {
        sources,
        overlay: Overlay::default(),
    }
}

/// Every signal of every fixture must also show the opposite outcome.
fn off(engine: &dyn Engine, fixture: &'static Fixture) -> Result<()> {
    let site = Site::shared();
    let visit = site.open(fixture.name);
    let lists = site.lists();
    let sources = lists.sources();
    let mut rules = rules(&sources);
    rules.overlay.enabled = false;
    let mut page = engine.open(&rules, &visit.url)?;
    if fixture.holds {
        site.holding(&visit, LIMIT)?;
        site.release(&visit);
    }
    let none = Limits::none();
    finish(site, &visit, page.host(), false, &none)?;
    site.check(&visit, false, &none)
}

fn on(engine: &dyn Engine, fixture: &'static Fixture) -> Result<()> {
    let site = Site::shared();
    let limits = engine.limits();
    let visit = site.open(fixture.name);
    let (lists, updated) = (site.lists(), site.updated_lists());
    let (first, second) = (lists.sources(), updated.sources());
    let mut rules = match fixture.name {
        "update-next" => rules(&second),
        _ => rules(&first),
    };
    let mut page = engine.open(&rules, &visit.url)?;
    if fixture.holds {
        // This document started under the old rules and must keep them.
        site.holding(&visit, LIMIT)?;
        rules.sources = &second;
        page.update(&rules)?;
        site.release(&visit);
    }
    if fixture.name == "stop" {
        stopped(&visit, &mut *page)?;
        return site.check(&visit, true, &limits);
    }
    finish(site, &visit, page.host(), true, &limits)?;
    site.check(&visit, true, &limits)?;
    if fixture.holds {
        // The next document in the same helper has the new rules.
        let next = site.open("update-next");
        page.next(&next.url)?;
        finish(site, &next, page.host(), true, &limits)?;
        site.check(&next, true, &limits)?;
    }
    if fixture.name.starts_with("switch") {
        // Off, and on again, in the same helper.
        let switch = SiteRule {
            host: site.names().host(Role::Switch).into(),
            exact: false,
            on: false,
        };
        for (sites, filtering) in [(vec![switch], false), (Vec::new(), true)] {
            rules.overlay.sites = sites;
            page.update(&rules)?;
            let visit = site.open(fixture.name);
            page.next(&visit.url)?;
            finish(site, &visit, page.host(), filtering, &limits)?;
            site.check(&visit, filtering, &limits)
                .with_context(|| format!("after a switch, filtering: {filtering}"))?;
        }
    }
    Ok(())
}

fn stopped(visit: &Visit, page: &mut dyn Running) -> Result<()> {
    let start = Instant::now();
    loop {
        let host = page.host();
        drop(host.take_frame());
        let found = |event| matches!(event, WebEvent::Stopped { url } if url == visit.url);
        if host.events().into_iter().any(found) {
            return Ok(());
        }
        ensure!(host.error().is_none(), "{:?}", host.error());
        ensure!(start.elapsed() < LIMIT, "no Stopped event");
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn without_filtering(engine: &dyn Engine) -> Result<()> {
    all(|fixture| off(engine, fixture))
}

pub fn with_filtering(engine: &dyn Engine) -> Result<()> {
    all(|fixture| on(engine, fixture))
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
