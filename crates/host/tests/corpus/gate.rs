//! No page may load before its rules are in use.
use crate::{
    engines::{Engine, Rules},
    fixtures::rules,
};
use anyhow::{Context, Result};
use mellow_probe::blocking::{Gate, Site, broken_rules, core};
use std::time::Duration;

/// Longer than any engine needs to start and ask for a page.
const WATCH: Duration = Duration::from_secs(8);

pub fn late(engine: &dyn Engine) -> Result<()> {
    let lists = Site::shared().lists();
    let sources = lists.sources();
    let gate = Gate::start()?;
    let _page = engine.open_late(&rules(&sources), &gate)?;
    let time = gate.opened(Duration::from_secs(20))?;
    eprintln!("{}: first request {time:?} after its rules", engine.name());
    Ok(())
}

pub fn broken(engine: &dyn Engine) -> Result<()> {
    let lists = Site::shared().lists();
    let sources = lists.sources();
    let good: Rules = rules(&sources);
    let target = core::Target {
        flavor: core::Flavor::Chromium,
        mobile: false,
    };
    let bytes = core::compile(target, &sources)?.bytes;
    for (name, file) in broken_rules(&bytes) {
        let gate = Gate::start()?;
        let mut page = engine.open_broken(&good, file.as_deref(), &gate.url())?;
        gate.stays_closed(WATCH, || page.host().error().is_some())
            .with_context(|| format!("{name} rules"))?;
        let error = page.host().error();
        anyhow::ensure!(error.is_some(), "{name} rules: no error for the owner");
    }
    Ok(())
}
