//! Stock CEF, through the same profile pipe as a Space.
use super::{Engine, Rules, Running, binary, size};
use anyhow::{Result, ensure};
use mellow_blocking::{Flavor, Target, compile};
use mellow_filters::Ready;
use mellow_host::{Host, SiteData};
use mellow_probe::blocking::Gate;
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub struct Chromium;
const TARGET: Target = Target {
    flavor: Flavor::Chromium,
    mobile: false,
};

struct Page {
    host: Box<dyn Host>,
    profile: SiteData,
    store: tempfile::TempDir,
}

fn install(
    profile: &mut SiteData,
    store: &Path,
    rules: &Rules,
    broken: Option<Option<&[u8]>>,
) -> Result<u64> {
    let file = compile(TARGET, rules.sources)?;
    let sha256 = file
        .sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let path = store.join(format!("{sha256}.rules"));
    if !path.exists()
        && let Some(data) = broken.unwrap_or(Some(&file.bytes))
    {
        fs::write(&path, data)?;
    }
    let library =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/ublock/library.json");
    let library = std::env::var_os(mellow_surface::LIBRARY)
        .map(PathBuf::from)
        .unwrap_or(library);
    profile.set_rules(rules.overlay.clone(), None);
    profile.set_compiled_rules(
        Ready {
            generation: 1,
            path,
            sha256,
        },
        library,
    )
}

fn launch(
    rules: &Rules,
    url: &str,
    broken: Option<Option<&[u8]>>,
    late: Option<&Gate>,
) -> Result<Box<dyn Running>> {
    let store = tempfile::tempdir()?;
    let mut profile = SiteData::default();
    install(&mut profile, store.path(), rules, broken)?;
    let pause = late.map(|gate| (gate, profile.defer_first_rules()));
    let host = profile.chromium(binary("MELLOW_CEF_OSR")?, url.into(), size(), true)?;
    if let Some((gate, (started, release))) = pause {
        started.recv_timeout(Duration::from_secs(10))?;
        gate.stays_closed(Duration::from_secs(1), || false)?;
        gate.ready();
        release.send(())?;
    }
    Ok(Box::new(Page {
        host,
        profile,
        store,
    }))
}

impl Engine for Chromium {
    fn name(&self) -> &'static str {
        "chromium"
    }
    fn open(&self, rules: &Rules, url: &str) -> Result<Box<dyn Running>> {
        launch(rules, url, None, None)
    }
    fn open_broken(
        &self,
        good: &Rules,
        file: Option<&[u8]>,
        url: &str,
    ) -> Result<Box<dyn Running>> {
        launch(good, url, Some(file), None)
    }
    fn open_late(&self, rules: &Rules, gate: &Gate) -> Result<Box<dyn Running>> {
        launch(rules, &gate.url(), None, Some(gate))
    }
}
impl Running for Page {
    fn host(&mut self) -> &mut dyn Host {
        self.host.as_mut()
    }
    fn update(&mut self, rules: &Rules) -> Result<()> {
        let generation = install(&mut self.profile, self.store.path(), rules, None)?;
        let start = Instant::now();
        while !self
            .profile
            .rules_applied(mellow_host::Engine::Chromium, generation)
        {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "missing RulesApplied({generation})"
            );
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
    fn next(&mut self, url: &str) -> Result<()> {
        self.host = self
            .profile
            .chromium(binary("MELLOW_CEF_OSR")?, url.into(), size(), true)?;
        Ok(())
    }
}
