//! Stock CEF, through the same profile pipe as a Space.
use super::{Engine, Rules, Running, binary, compiled, size};
use anyhow::{Result, ensure};
use mellow_blocking::{Flavor, Target};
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
    profile.set_rules(rules.overlay.clone(), None)?;
    install_base(profile, store, rules, broken)
}

fn install_base(
    profile: &mut SiteData,
    store: &Path,
    rules: &Rules,
    broken: Option<Option<&[u8]>>,
) -> Result<u64> {
    let file = compiled(TARGET, rules.sources)?;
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

#[test]
#[ignore = "requires stock CEF"]
fn ordinary_spaces_share_storage_without_sharing_policies() -> Result<()> {
    use crate::fixtures::{finish, rules};
    use mellow_host::{WebAction, WebEvent};
    use mellow_model::Id;
    use mellow_probe::blocking::{Limits, Site};

    fn wait(host: &dyn Host, condition: impl Fn(&WebEvent) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            if host.events().iter().any(&condition) {
                return Ok(());
            }
            ensure!(host.error().is_none(), "{:?}", host.error());
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "missing view event"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    let site = Site::shared();
    let lists = site.lists();
    let sources = lists.sources();
    let limits = Limits::of("chromium").unwrap();
    let store = tempfile::tempdir()?;
    let mut profile = SiteData::keyed(None);
    install_base(&mut profile, store.path(), &rules(&sources), None)?;
    let (a, b) = (Id::new_v4(), Id::new_v4());
    let on = profile.set_rules_for(b, Default::default(), Some(true))?;
    let off = profile.set_rules_for(a, Default::default(), Some(false))?;
    let browser = mellow_host::Chromium {
        path: binary("MELLOW_CEF_OSR")?,
    };
    let background = site.open("frames");
    let front = site.open("frames");
    assert!(
        profile
            .open_chromium(&browser, front.url.clone(), size())
            .is_err()
    );
    let mut second = profile.open_chromium_in(b, &browser, background.url.clone(), size())?;
    let mut first = profile.open_chromium_in(a, &browser, front.url.clone(), size())?;
    wait(&*second, |e| *e == WebEvent::RulesApplied(on))?;
    wait(&*first, |e| *e == WebEvent::RulesApplied(off))?;
    finish(site, &front, &mut *first, false, &limits)?;
    site.check(&front, false, &limits)?;
    finish(site, &background, &mut *second, true, &limits)?;
    site.check(&background, true, &limits)?;
    second.web(WebAction::Reload { fresh: true });
    wait(
        &*second,
        |e| matches!(e, WebEvent::Filtering {enabled:true, blocked, ..} if *blocked >= 4),
    )?;
    let popup = site.open("popup");
    second.web(WebAction::Load(popup.url.clone()));
    finish(site, &popup, &mut *second, true, &limits)?;
    site.check(&popup, true, &limits)?;
    let changed = profile.set_rules_for(b, Default::default(), Some(false))?;
    wait(&*second, |e| *e == WebEvent::RulesApplied(changed))?;
    let next = site.open("frames");
    second.web(WebAction::Load(next.url.clone()));
    finish(site, &next, &mut *second, false, &limits)?;
    site.check(&next, false, &limits)?;
    assert!(!first.events().contains(&WebEvent::RulesApplied(changed)));
    profile.drop_space(b);
    assert!(
        profile
            .open_chromium_in(b, &browser, front.url.clone(), size())
            .is_err()
    );
    first.web(WebAction::Reload { fresh: true });
    wait(&*first, |e| {
        matches!(
            e,
            WebEvent::Filtering {
                enabled: false,
                blocked: 0,
                ..
            }
        )
    })?;
    assert!(!first.rules_unusable());
    Ok(())
}
