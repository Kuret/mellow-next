//! WebKit. Owned by WP8. Its helper is in `MELLOW_WEBKIT`.
use super::{Engine, Rules, Running, binary, size, write_rules};
use anyhow::{Result, ensure};
use mellow_filters::Ready;
use mellow_host::{Host, SiteData};
use mellow_probe::blocking::{
    Gate,
    core::{Flavor, Target, webkit_lists},
};
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

pub struct WebKit;

const TARGET: Target = Target {
    flavor: Flavor::WebKit,
    mobile: false,
};

struct Page {
    // The helper stops before its folder goes away.
    host: Option<Box<dyn Host>>,
    profile: SiteData,
    folder: tempfile::TempDir,
}

fn library() -> PathBuf {
    std::env::var_os(mellow_surface::LIBRARY).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/ublock/library.json"),
        PathBuf::from,
    )
}

impl Page {
    fn new(rules: &Rules) -> Result<Self> {
        let mut page = Self {
            host: None,
            profile: SiteData::default(),
            folder: tempfile::tempdir()?,
        };
        page.install(rules)?;
        Ok(page)
    }

    /// What the list manager does in the app: a rules file and the lists
    /// that WebKit compiles, each named by its checksum.
    fn install(&mut self, rules: &Rules) -> Result<u64> {
        let folder = self.folder.path().join("rules");
        fs::create_dir_all(&folder)?;
        let (path, digest) = write_rules(rules, TARGET, &folder)?;
        let mut lists = Vec::new();
        for list in webkit_lists(TARGET, rules.sources, "")? {
            fs::write(folder.join(format!("{}.json", list.id)), list.json)?;
            lists.push(list.id);
        }
        let ready = Ready {
            generation: 1,
            sha256: digest.iter().map(|b| format!("{b:02x}")).collect(),
            path,
        };
        let listed = self
            .profile
            .set_compiled_webkit_rules(ready, lists, library())?;
        let set = self.profile.set_rules(rules.overlay.clone(), None)?;
        Ok(set.max(listed))
    }

    fn show(&mut self, url: &str) -> Result<()> {
        let binary = binary("MELLOW_WEBKIT")?;
        self.host = Some(self.profile.webkit(binary, url.into(), size(), true)?);
        Ok(())
    }
}

impl Running for Page {
    fn host(&mut self) -> &mut dyn Host {
        &mut **self.host.as_mut().expect("an open page")
    }

    fn update(&mut self, rules: &Rules) -> Result<()> {
        let generation = self.install(rules)?;
        let start = Instant::now();
        while !self
            .profile
            .rules_applied(mellow_host::Engine::WebKit, generation)
        {
            ensure!(
                start.elapsed() < Duration::from_secs(20),
                "WebKit did not confirm its rules."
            );
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn next(&mut self, url: &str) -> Result<()> {
        // Keep the earlier view until the new one exists, so that both
        // really are in the same helper.
        self.show(url)
    }
}

impl Engine for WebKit {
    fn name(&self) -> &'static str {
        "webkit"
    }

    fn open(&self, rules: &Rules, url: &str) -> Result<Box<dyn Running>> {
        let mut page = Page::new(rules)?;
        page.show(url)?;
        Ok(Box::new(page))
    }

    fn open_broken(
        &self,
        good: &Rules,
        file: Option<&[u8]>,
        url: &str,
    ) -> Result<Box<dyn Running>> {
        let mut page = Page::new(good)?;
        for entry in fs::read_dir(page.folder.path().join("rules"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|kind| kind == "rules") {
                match file {
                    Some(bytes) => fs::write(path, bytes)?,
                    None => fs::remove_file(path)?,
                }
            }
        }
        page.show(url)?;
        Ok(Box::new(page))
    }

    fn open_late(&self, rules: &Rules, gate: &Gate) -> Result<Box<dyn Running>> {
        let mut page = Page::new(rules)?;
        let (connected, release) = page.profile.defer_first_rules();
        page.show(&gate.url())?;
        connected.recv_timeout(Duration::from_secs(20))?;
        gate.stays_closed(Duration::from_secs(3), || page.host().error().is_some())?;
        gate.ready();
        release.send(())?;
        Ok(Box::new(page))
    }
}
