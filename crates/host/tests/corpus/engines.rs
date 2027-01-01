//! What a test needs from an engine. Each adapter package owns one file in
//! `engines/`. This file and the tests themselves are shared.
mod chromium;
mod gecko;
mod ladybird;
// Mellow opens WebKitGTK on Linux only.
#[cfg(target_os = "linux")]
mod webkit;

pub use chromium::Chromium;
pub use gecko::Gecko;
pub use ladybird::Ladybird;
#[cfg(target_os = "linux")]
pub use webkit::WebKit;

use anyhow::{Context, Result, bail};
use mellow_host::{Host, Size};
use mellow_probe::blocking::{
    Gate, Limits,
    core::{Compiled, Source, Target, Trust, compile},
};
use mellow_surface::Overlay;
use std::{
    env,
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Everything that decides what is blocked. Compile `sources` for your own
/// `Target`; the overlay travels as it is.
#[derive(Clone, Debug)]
pub struct Rules<'a> {
    pub sources: &'a [Source<'a>],
    /// `enabled: false` is a run without filtering. A helper never starts
    /// without rules at all.
    pub overlay: Overlay,
}

/// One engine. The bodies here say "not connected", so a file can be filled
/// in one function at a time.
pub trait Engine: Sync {
    /// The name of its file in `crates/probe/src/blocking/limits/`.
    fn name(&self) -> &'static str;

    /// Start a helper of its own with these rules and open the page.
    fn open(&self, rules: &Rules, url: &str) -> Result<Box<dyn Running>> {
        let _ = (rules, url);
        bail!("{} is not connected yet.", self.name())
    }

    /// Start a helper whose rules file has these bytes, or no file at all, and
    /// open the page. Don't fall back to other rules. The checksum is the one
    /// of the good file.
    fn open_broken(
        &self,
        good: &Rules,
        file: Option<&[u8]>,
        url: &str,
    ) -> Result<Box<dyn Running>> {
        let _ = (good, file, url);
        bail!("{} has no run with broken rules yet.", self.name())
    }

    /// Start a helper, hold its rules back, and check with
    /// `gate.stays_closed` that it asks for nothing. Then call `gate.ready()`
    /// and send the rules, in that order.
    fn open_late(&self, rules: &Rules, gate: &Gate) -> Result<Box<dyn Running>> {
        let _ = (rules, gate);
        bail!("{} has no run with late rules yet.", self.name())
    }

    fn limits(&self) -> Limits {
        Limits::of(self.name()).expect("a file with limits")
    }
}

/// A page in a running helper.
pub trait Running {
    fn host(&mut self) -> &mut dyn Host;

    /// Replace the rules. Return when the helper has confirmed them.
    fn update(&mut self, rules: &Rules) -> Result<()>;

    /// Open another page in the same helper, in place of this one or beside
    /// it. `host` then returns the new page.
    fn next(&mut self, url: &str) -> Result<()>;
}

/// For the adapters, until each of them is connected.
#[allow(dead_code)]
pub fn size() -> Size {
    Size::new(720, 460)
}

/// The helper's path from the environment.
#[allow(dead_code)]
pub fn binary(variable: &str) -> Result<PathBuf> {
    let path = env::var_os(variable).with_context(|| format!("Set {variable}."))?;
    Ok(path.into())
}

/// The compiled lists. A test compiles the same ones only once, so a change of
/// settings isn't timed together with a compile that the app wouldn't do.
#[allow(dead_code)]
pub fn compiled(target: Target, sources: &[Source]) -> Result<Arc<Compiled>> {
    type Key = (Target, Vec<(String, String, bool, bool)>);
    static DONE: Mutex<Vec<(Key, Arc<Compiled>)>> = Mutex::new(Vec::new());
    let list = |s: &Source| {
        let trusted = s.trust == Trust::Trusted;
        (s.id.to_owned(), s.text.to_owned(), trusted, s.stop)
    };
    let key = (target, sources.iter().map(list).collect());
    // Held during a compile, so two tests never do the same work.
    let mut done = DONE.lock().unwrap();
    if let Some((_, found)) = done.iter().find(|(k, _)| *k == key) {
        return Ok(found.clone());
    }
    let result = Arc::new(compile(target, sources)?);
    done.push((key, result.clone()));
    Ok(result)
}

/// Compile for an engine and write the file the way the app does: the name is
/// the checksum. The folder lives as long as the test needs it.
#[allow(dead_code)]
pub fn write_rules(
    rules: &Rules,
    target: Target,
    folder: &std::path::Path,
) -> Result<(PathBuf, [u8; 32])> {
    let compiled = compiled(target, rules.sources)?;
    let name: String = compiled.sha256.iter().map(|b| format!("{b:02x}")).collect();
    let file = folder.join(format!("{name}.rules"));
    std::fs::write(&file, &compiled.bytes)?;
    Ok((file, compiled.sha256))
}
