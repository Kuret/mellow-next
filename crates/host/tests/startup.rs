//! Record the last working stage on intermittent cold starts. Each sample
//! gets a separate helper process, including any sample after a timeout.
mod support;
use anyhow::{Context, Result, ensure};
use mellow_host::{Host, OpeningStatus, SiteData, Size, WebEvent};
use mellow_probe::Probe;
use std::{
    env,
    num::NonZeroU32,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
#[path = "startup/retention.rs"]
mod retention;

const COLD_LIMIT: Duration = Duration::from_secs(8);
const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Default, Debug)]
struct Evidence {
    preparing: Option<u128>,
    prepared: Option<u128>,
    dispatched: Option<u128>,
    version: Option<u128>,
    request: Option<u128>,
    navigation: Option<u128>,
    title: Option<u128>,
    pixels: Option<u128>,
    ready: Option<u128>,
    host_reply: Option<u128>,
    document_reply: Option<u128>,
    error: Option<i32>,
}

impl Evidence {
    fn loaded(&self, dedicated: bool) -> bool {
        (dedicated || self.dispatched.is_some())
            && self.version.is_some()
            && self.request.is_some()
            && self.navigation.is_some()
            && self.title.is_some()
            && self.pixels.is_some()
            && self.ready.is_some()
    }

    fn observe(&mut self, host: &dyn Host, url: &str, now: u128) {
        // Polling can miss intermediate states. A later one bounds the
        // earlier steps, since Open must wait for this specific Prepare.
        if self.dispatched.is_none()
            && let Some(stage) = host.opening_status()
        {
            if stage != OpeningStatus::Queued {
                self.preparing.get_or_insert(now);
            }
            if matches!(stage, OpeningStatus::Prepared | OpeningStatus::Dispatched) {
                self.prepared.get_or_insert(now);
            }
            if stage == OpeningStatus::Dispatched {
                self.dispatched = Some(now);
            }
        }
        for event in host.events() {
            match event {
                WebEvent::Version(_) => {
                    self.version.get_or_insert(now);
                }
                WebEvent::Address { url: address, .. } if address == url => {
                    self.navigation.get_or_insert(now);
                }
                WebEvent::Title { title, .. } if title == "Mellow test page" => {
                    self.title.get_or_insert(now);
                }
                WebEvent::Pulse(id) if id.get() % 2 == 1 => self.host_reply = Some(now),
                WebEvent::Pulse(_) => self.document_reply = Some(now),
                WebEvent::Failure { code, .. } => self.error = Some(code),
                _ => {}
            }
        }
        if self.pixels.is_none()
            && host
                .take_frame()
                .is_some_and(|frame| frame.pixels.starts_with(&[0xf6, 0xfc, 0xff, 0xff]))
        {
            self.pixels = Some(now);
        }
    }
}

type Launch = fn(Option<&mut SiteData>, String, Size) -> Result<Box<dyn Host>>;

async fn attempt(
    site: &Probe,
    index: usize,
    profile: Option<&mut SiteData>,
    launch: Launch,
) -> Result<bool> {
    let (id, url) = site.open(false);
    let start = Instant::now();
    let dedicated = profile.is_none();
    let host = launch(profile, url.clone(), Size::new(720, 460))?;
    let mut seen = Evidence::default();
    let mut next = Duration::from_secs(2);
    let mut id_pulse = NonZeroU32::MIN;
    let mut slow = false;
    loop {
        let age = start.elapsed();
        let now = age.as_millis();
        seen.observe(&*host, &url, now);
        let counts = site.counters(id).unwrap();
        if counts.page > 0 {
            seen.request.get_or_insert(now);
        }
        if counts.ready > 0 {
            seen.ready.get_or_insert(now);
        }
        if !slow && age >= COLD_LIMIT {
            eprintln!("Slow start {index} at {now} ms {seen:?}");
            slow = true;
        }
        if let Some(reason) = host.error() {
            eprintln!("Host failure at {now} ms {seen:?} {reason}");
            return Ok(false);
        }
        if seen.loaded(dedicated) || age >= DEADLINE || seen.error.is_some() {
            println!("Start {index} at {now} ms {seen:?}");
            return Ok(!slow && seen.loaded(dedicated) && seen.error.is_none());
        }
        if age >= next {
            // Differentiate the helper's UI thread from the renderer. These
            // messages never trigger a reload or retry of the navigation.
            host.pulse(id_pulse, false);
            host.pulse(id_pulse.checked_add(1).unwrap(), true);
            id_pulse = id_pulse.checked_add(2).unwrap();
            next = age + Duration::from_secs(2);
        }
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
}

#[tokio::test]
#[ignore = "requires a packaged Chromium helper"]
async fn chromium_starts() -> Result<()> {
    starts("Chromium", |profile, url, size| {
        let chromium = mellow_host::chromium().context("Chromium missing")?;
        match profile {
            Some(data) => data.open_chromium(&chromium, url, size),
            None => mellow_host::compare_chromium(url, size, false),
        }
    })
    .await
}

#[tokio::test]
#[ignore = "requires a packaged Gecko helper"]
async fn gecko_starts() -> Result<()> {
    starts("Gecko", |profile, url, size| {
        let path = env::var("MELLOW_GECKO")?.into();
        match profile {
            Some(data) => data.gecko(path, url, size),
            None => mellow_host::browse_gecko(path, url, size),
        }
    })
    .await
}

async fn starts(engine: &str, launch: Launch) -> Result<()> {
    support::seed();
    let n: usize = env::var("MELLOW_TEST_STARTS")
        .unwrap_or_else(|_| "2".into())
        .parse()?;
    ensure!((1..=1000).contains(&n));
    let site = Probe::start().await?;
    let dir = tempfile::tempdir()?;
    let mut missed = 0;
    let reserve = || mellow_sites::Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let saved = (env::var("MELLOW_TEST_REOPEN").as_deref() == Ok("1"))
        .then(reserve)
        .transpose()?;
    let dedicated = env::var("MELLOW_TEST_DEDICATED").as_deref() == Ok("1");
    ensure!(!dedicated || saved.is_none());
    for index in 1..=n {
        let mut profile = if let Some(store) = &saved {
            SiteData::saved(store.clone())
        } else if dedicated || index % 2 == 1 {
            SiteData::default()
        } else {
            SiteData::saved(reserve()?)
        };
        if !attempt(&site, index, (!dedicated).then_some(&mut profile), launch).await? {
            missed += 1;
        }
        drop(profile.retire());
        site.clear();
    }
    ensure!(
        missed == 0,
        "{missed}/{n} {engine} starts missed the local page deadline"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires packaged Chromium and Gecko helpers"]
async fn pair_starts() -> Result<()> {
    support::seed();
    let site = Probe::start().await?;
    let mut profile = SiteData::default();
    let mut panes = vec![];
    let start = Instant::now();
    for engine in ["Chromium", "Gecko"] {
        let (id, url) = site.open(false);
        let host = profile.compare(engine, url.clone(), Size::new(720, 460))?;
        panes.push((engine, id, url, host, Evidence::default()));
    }
    loop {
        let age = start.elapsed();
        let mut ready = true;
        for (engine, id, url, host, seen) in &mut panes {
            let now = age.as_millis();
            seen.observe(&**host, url, now);
            let counts = site.counters(*id).unwrap();
            if counts.page > 0 {
                seen.request.get_or_insert(now);
            }
            if counts.ready > 0 {
                seen.ready.get_or_insert(now);
            }
            if let Some(reason) = host.error() {
                anyhow::bail!("{engine} failed: {reason} {seen:?}");
            }
            ensure!(seen.error.is_none(), "{engine} failed: {seen:?}");
            if !seen.loaded(false) {
                ensure!(age < DEADLINE, "{engine} did not load: {seen:?}");
                ready = false;
            }
        }
        if ready {
            for (engine, _, _, _, seen) in panes {
                println!("{engine} {seen:?}");
            }
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
}
