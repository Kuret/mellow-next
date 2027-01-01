//! Ladybird. Owned by WP9. Its helper is in `MELLOW_LADYBIRD_BROWSER`, and on
//! Linux its browser in `MELLOW_LADYBIRD_RUNTIME`. Build with the feature
//! `windows-ladybird`.
use super::Engine;

pub struct Ladybird;

impl Engine for Ladybird {
    fn name(&self) -> &'static str {
        "ladybird"
    }

    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    fn open(&self, rules: &super::Rules, url: &str) -> anyhow::Result<Box<dyn super::Running>> {
        Ok(Box::new(connected::Page::start(rules, None, None, url)?))
    }

    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    fn open_broken(
        &self,
        good: &super::Rules,
        file: Option<&[u8]>,
        url: &str,
    ) -> anyhow::Result<Box<dyn super::Running>> {
        let page = connected::Page::start(good, Some(file), None, url)?;
        Ok(Box::new(page))
    }

    #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
    fn open_late(
        &self,
        rules: &super::Rules,
        gate: &mellow_probe::blocking::Gate,
    ) -> anyhow::Result<Box<dyn super::Running>> {
        let page = connected::Page::start(rules, None, Some(gate), &gate.url())?;
        Ok(Box::new(page))
    }
}

#[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
mod connected {
    use crate::engines::{Rules, Running, binary, size};
    use anyhow::{Result, ensure};
    use mellow_host::{Engine, Host, SiteData};
    use mellow_probe::blocking::{
        Gate,
        core::{Flavor, Target, ladybird_text},
    };
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        path::{Path, PathBuf},
        thread,
        time::{Duration, Instant},
    };

    /// The host is dropped before the profile, and the folder last.
    pub struct Page {
        host: Box<dyn Host>,
        profile: SiteData,
        binary: PathBuf,
        folder: tempfile::TempDir,
    }

    /// Ladybird compiles plain text itself. The name is the checksum.
    fn publish(rules: &Rules, folder: &Path) -> Result<mellow_filters::Ready> {
        let target = Target {
            flavor: Flavor::Ladybird,
            mobile: false,
        };
        let text = ladybird_text(target, rules.sources);
        let sha256: String = Sha256::digest(&text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        fs::write(folder.join(format!("{sha256}.txt")), text)?;
        // The host's test hook takes the folder and the checksum from a name
        // for compiled rules. The helper asks for the text.
        Ok(mellow_filters::Ready {
            generation: 1,
            path: folder.join(format!("{sha256}.rules")),
            sha256,
        })
    }

    fn install(profile: &mut SiteData, rules: &Rules, folder: &Path) -> Result<u64> {
        let ready = publish(rules, folder)?;
        // Ladybird has no use for the scriptlet library.
        profile.set_compiled_rules(ready, folder.join("library.json"))?;
        Ok(profile.set_rules(rules.overlay.clone(), None))
    }

    impl Page {
        pub fn start(
            rules: &Rules,
            replace: Option<Option<&[u8]>>,
            gate: Option<&Gate>,
            url: &str,
        ) -> Result<Self> {
            let folder = tempfile::tempdir()?;
            let binary = binary("MELLOW_LADYBIRD_BROWSER")?;
            let mut profile = SiteData::default();
            install(&mut profile, rules, folder.path())?;
            if let Some(bytes) = replace {
                let file = publish(rules, folder.path())?.path.with_extension("txt");
                match bytes {
                    Some(bytes) => fs::write(file, bytes)?,
                    None => fs::remove_file(file)?,
                }
            }
            let held = gate.map(|gate| (gate, profile.defer_first_rules()));
            let host = profile.ladybird(binary.clone(), url.to_owned(), size())?;
            if let Some((gate, (started, release))) = held {
                started.recv_timeout(Duration::from_secs(10))?;
                gate.stays_closed(Duration::from_secs(3), || host.error().is_some())?;
                gate.ready();
                release.send(())?;
            }
            Ok(Self {
                host,
                profile,
                binary,
                folder,
            })
        }
    }

    impl Running for Page {
        fn host(&mut self) -> &mut dyn Host {
            &mut *self.host
        }

        fn update(&mut self, rules: &Rules) -> Result<()> {
            let generation = install(&mut self.profile, rules, self.folder.path())?;
            let start = Instant::now();
            while !self.profile.rules_applied(Engine::Ladybird, generation) {
                ensure!(self.host.error().is_none(), "{:?}", self.host.error());
                ensure!(
                    start.elapsed() < Duration::from_secs(10),
                    "rules not applied"
                );
                thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        }

        fn next(&mut self, url: &str) -> Result<()> {
            let (binary, url) = (self.binary.clone(), url.to_owned());
            self.host = self.profile.ladybird(binary, url, size())?;
            Ok(())
        }
    }
}
