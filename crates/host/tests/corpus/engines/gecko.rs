//! Exercise the real pooled Gecko helper, including its initial Prepare.
use super::{Engine, Rules, Running, binary, size, write_rules};
use anyhow::{Result, ensure};
use mellow_filters::Ready;
use mellow_host::{Host, SiteData, WebAction};
use mellow_probe::blocking::{
    Gate,
    core::{Flavor, Target},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub struct Gecko;

struct Page {
    host: Box<dyn Host>,
    space: SiteData,
    dir: TempDir,
}

fn prepare(dir: &Path, rules: &Rules) -> Result<Ready> {
    let target = Target {
        flavor: Flavor::Gecko,
        mobile: false,
    };
    let (path, hash) = write_rules(rules, target, dir)?;
    Ok(Ready {
        generation: 1,
        sha256: hash.iter().map(|b| format!("{b:02x}")).collect(),
        path,
    })
}

fn install(space: &mut SiteData, rules: &Rules, file: Ready) -> Result<u64> {
    let library = env::var_os(mellow_surface::LIBRARY)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/ublock/library.json")
        });
    space.set_compiled_rules(file, library)?;
    space.set_rules(rules.overlay.clone(), None)
}

fn start(
    mut space: SiteData,
    dir: TempDir,
    file: Ready,
    rules: &Rules,
    url: &str,
) -> Result<(Page, u64)> {
    let generation = install(&mut space, rules, file)?;
    let host = space.gecko(binary("MELLOW_GECKO")?, url.into(), size())?;
    Ok((Page { host, space, dir }, generation))
}

// tools/replay.sh supplies a one-day root inside a network namespace.
// Gecko has its own NSS database. Restrict trust to this test's TempDir.
fn profile(dir: &Path) -> Result<SiteData> {
    let Some(certificate) = env::var_os("CORPUS_ROOT_CERTIFICATE") else {
        return Ok(SiteData::default());
    };
    let store = mellow_sites::Store::reserve(dir, mellow_model::Id::new_v4())?;
    let lease = store.claim(mellow_sites::Engine::Gecko)?;
    let mut database = std::ffi::OsString::from("sql:");
    database.push(lease.path());
    for operation in ["-N", "-A"] {
        let mut command = std::process::Command::new("certutil");
        command.arg(operation).arg("-d").arg(&database);
        if operation == "-N" {
            command.arg("--empty-password");
        } else {
            command
                .args(["-n", "corpus", "-t", "C,,", "-i"])
                .arg(&certificate);
        }
        ensure!(command.status()?.success(), "certutil {operation}");
    }
    drop(lease);
    Ok(SiteData::saved(store))
}

impl Engine for Gecko {
    fn name(&self) -> &'static str {
        "gecko"
    }

    fn open(&self, rules: &Rules, url: &str) -> Result<Box<dyn Running>> {
        let dir = tempfile::tempdir()?;
        let file = prepare(dir.path(), rules)?;
        let (page, generation) = start(profile(dir.path())?, dir, file, rules, url)?;
        page.confirm(generation)?;
        Ok(Box::new(page))
    }

    fn open_late(&self, rules: &Rules, gate: &Gate) -> Result<Box<dyn Running>> {
        let dir = tempfile::tempdir()?;
        let file = prepare(dir.path(), rules)?;
        let mut space = SiteData::default();
        let (connected, release) = space.defer_first_rules();
        let (page, generation) = start(space, dir, file, rules, &gate.url())?;
        connected.recv_timeout(Duration::from_secs(20))?;
        gate.stays_closed(Duration::from_secs(1), || page.host.error().is_some())?;
        gate.ready();
        release.send(())?;
        page.confirm(generation)?;
        Ok(Box::new(page))
    }

    fn open_broken(
        &self,
        good: &Rules,
        bytes: Option<&[u8]>,
        url: &str,
    ) -> Result<Box<dyn Running>> {
        let dir = tempfile::tempdir()?;
        let file = prepare(dir.path(), good)?;
        match bytes {
            Some(data) => fs::write(&file.path, data)?,
            None => fs::remove_file(&file.path)?,
        }
        Ok(Box::new(
            start(SiteData::default(), dir, file, good, url)?.0,
        ))
    }
}

impl Running for Page {
    fn host(&mut self) -> &mut dyn Host {
        self.host.as_mut()
    }

    fn update(&mut self, rules: &Rules) -> Result<()> {
        let file = prepare(self.dir.path(), rules)?;
        let generation = install(&mut self.space, rules, file)?;
        self.confirm(generation)
    }

    fn next(&mut self, url: &str) -> Result<()> {
        self.host.web(WebAction::Load(url.into()));
        Ok(())
    }
}

impl Page {
    fn confirm(&self, generation: u64) -> Result<()> {
        let start = Instant::now();
        while !self
            .space
            .rules_applied(mellow_host::Engine::Gecko, generation)
        {
            ensure!(self.host.error().is_none(), "{:?}", self.host.error());
            ensure!(
                start.elapsed() < Duration::from_secs(20),
                "missing RulesApplied({generation})"
            );
            drop(self.host.take_frame());
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}
