//! No page may load before its rules are in use.
use crate::{
    engines::{Engine, Rules},
    fixtures::rules,
};
use anyhow::{Context, Result};
use mellow_probe::blocking::{Gate, Site, broken_rules, core};
use std::time::Duration;

/// Until the helper has answered its rules file, on a busy machine.
const PREPARE: Duration = Duration::from_secs(60);
/// After the refusal nothing may arrive in this time. It is a window to look
/// in, not a deadline, and always runs in full.
const WATCH: Duration = Duration::from_secs(2);

pub fn late(engine: &dyn Engine) -> Result<()> {
    let lists = Site::shared().lists();
    let sources = lists.sources();
    let gate = Gate::start()?;
    let _page = engine.open_late(&rules(&sources), &gate)?;
    let time = gate.opened(PREPARE)?;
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
        // The gate is watched from the first moment, not only after the answer.
        gate.stays_closed(PREPARE, || page.host().error().is_some())
            .with_context(|| format!("{name} rules"))?;
        let error = page.host().error();
        anyhow::ensure!(error.is_some(), "{name} rules: no error for the owner");
        gate.stays_closed(WATCH, || false)
            .with_context(|| format!("{name} rules, after the refusal"))?;
    }
    Ok(())
}
