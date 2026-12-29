//! Check the same local page and evidence used on phones against the real
//! desktop engines. A missing write must never count as a clean profile.
use super::*;
use mellow_host::SiteData;
use mellow_probe::{Counters, Probe};

#[tokio::test]
#[ignore = "requires the Chromium helper"]
async fn browser_mobile_storage_probe() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    exercise(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true)).await
}

#[tokio::test]
#[ignore = "requires the Gecko helper"]
async fn gecko_mobile_storage_probe() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    exercise(|profile, url, size| profile.gecko(binary.clone().into(), url, size)).await
}

#[cfg(all(target_os = "linux", feature = "webkit-tests"))]
#[tokio::test]
#[ignore = "requires the WebKit helper"]
async fn webkit_mobile_storage_probe() -> Result<()> {
    let binary = env::var("MELLOW_WEBKIT")?;
    exercise(|profile, url, size| profile.webkit(binary.clone().into(), url, size, true)).await
}

async fn read(
    host: &dyn Host,
    counters: impl Fn() -> Counters,
    fresh: u32,
    restored: u32,
    reused_tab: u32,
) -> Result<()> {
    let start = Instant::now();
    loop {
        if let Some(reason) = host.error() {
            bail!("{reason}");
        }
        let c = counters();
        if c.ready >= fresh + restored {
            ensure!(
                c.ready == fresh + restored
                    && c.stored == c.ready
                    && c.leaks == 0
                    && c.fresh == fresh
                    && c.restored == restored
                    && c.reused_tab == reused_tab,
                "Unexpected storage results {c:?}"
            );
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "Storage probe timed out {c:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn exercise(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Probe::start().await?;
    let size = Size::new(480, 760);
    let mut regular = SiteData::default();
    let mut private = SiteData::default();
    let (a, url) = site.storage(0);
    let first = launch(&mut regular, url, size)?;
    let count = || site.counters(a).unwrap();
    read(&*first, count, 1, 0, 0).await?;
    first.web(A::Reload { fresh: true });
    read(&*first, count, 1, 1, 1).await?;
    drop(first);

    let (b, url) = site.storage(1);
    let isolated = launch(&mut private, url, size)?;
    read(&*isolated, || site.counters(b).unwrap(), 1, 0, 0).await?;

    let mut second = SiteData::default();
    let (other, url) = site.storage(2);
    let separate = launch(&mut second, url, size)?;
    read(&*separate, || site.counters(other).unwrap(), 1, 0, 0).await?;

    let (c, url) = site.storage(0);
    let next = launch(&mut regular, url, size)?;
    read(&*next, || site.counters(c).unwrap(), 0, 1, 0).await?;
    let (d, url) = site.storage(1);
    let sibling = launch(&mut private, url, size)?;
    read(&*sibling, || site.counters(d).unwrap(), 0, 1, 0).await?;
    let (again, url) = site.storage(2);
    let reloaded = launch(&mut second, url, size)?;
    read(&*reloaded, || site.counters(again).unwrap(), 0, 1, 0).await
}
