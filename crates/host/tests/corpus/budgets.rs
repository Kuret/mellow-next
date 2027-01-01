//! Time and memory, with the default lists that the app ships. Run one engine
//! on a quiet machine, with a release build of its helper. `STARTS` overrides the twenty starts of a candidate.
use crate::{
    engines::{Engine, Rules},
    fixtures::{finish, rules},
};
use anyhow::{Context, Result, ensure};
use mellow_probe::{
    blocking::{Gate, Limits, Site},
    budget::{self, Memory, Samples, Tree},
    corpus::replay::{default_lists, sources},
};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(20);

fn starts() -> usize {
    let given = std::env::var("STARTS").ok().and_then(|n| n.parse().ok());
    given.unwrap_or(20)
}

/// From the release of the rules, and from the start of the process, to the
/// first request. Both include everything between, so they are upper limits.
fn start(engine: &dyn Engine, rules: &Rules) -> Result<(Duration, Duration)> {
    let gate = Gate::start()?;
    let page = engine.open(rules, &gate.url())?;
    let began = Instant::now();
    while gate.requests().is_empty() {
        ensure!(began.elapsed() < LIMIT, "the page was never requested");
        thread::sleep(Duration::from_millis(1));
    }
    let launch = Tree::helpers()?.age()?;
    drop(page);
    let gate = Gate::start()?;
    let _page = engine.open_late(rules, &gate)?;
    Ok((gate.opened(LIMIT)?, launch))
}

/// Private memory of the helper once the same page has settled.
fn memory(engine: &dyn Engine, rules: &Rules) -> Result<u64> {
    let site = Site::shared();
    let visit = site.open("cosmetic");
    let mut page = engine.open(rules, &visit.url)?;
    finish(site, &visit, page.host(), true, &Limits::none())?;
    thread::sleep(Duration::from_secs(2));
    Tree::helpers()?.private_kib()
}

pub fn budgets(engine: &dyn Engine) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lists = default_lists(&root.join("resources/lists"))?;
    let sources = sources(&lists);
    let full = rules(&sources);
    let site = Site::shared();
    let tiny = site.lists();
    let tiny = tiny.sources();
    let mut problems = Vec::new();
    let mut note = |result: Result<()>| {
        if let Err(error) = result {
            problems.push(format!("{error:#}"));
        }
    };

    let (mut ready, mut launch) = (Samples::default(), Samples::default());
    for _ in 0..starts() {
        let (after_rules, after_launch) = start(engine, &full)?;
        ready.add(after_rules);
        launch.add(after_launch);
    }
    println!(
        "{}: rules to first request p50 {:?} p95 {:?}, launch to first request p50 {:?} p95 {:?}",
        engine.name(),
        ready.percentile(50),
        ready.percentile(95),
        launch.percentile(50),
        launch.percentile(95)
    );
    if engine.name() == "chromium" {
        note(budget::CHROMIUM_FIRST_REQUEST.check(&launch));
    }

    let visit = site.open("cosmetic");
    let mut page = engine.open(&full, &visit.url)?;
    finish(site, &visit, page.host(), true, &Limits::none())?;
    let mut change = Samples::default();
    let mut overlay = full.clone();
    for _ in 0..starts() {
        // A site switch, which only changes the overlay.
        overlay.overlay.enabled = !overlay.overlay.enabled;
        let began = Instant::now();
        page.update(&overlay)?;
        change.add(began.elapsed());
    }
    note(budget::SETTINGS.check(&change));
    drop(page);

    let used = Memory {
        without: memory(engine, &rules(&tiny)).context("a few rules")?,
        with: memory(engine, &full).context("the default lists")?,
    };
    note(used.check(match engine.name() {
        "gecko" => budget::MEMORY_GECKO_KIB,
        _ => budget::MEMORY_KIB,
    }));
    ensure!(problems.is_empty(), "\n{}", problems.join("\n"));
    Ok(())
}
