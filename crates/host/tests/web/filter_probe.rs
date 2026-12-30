//! The first page in Mellow Checks on Android must work with the stock
//! extension. The unfiltered run checks every route before testing absence.
use super::*;
use mellow_probe::Probe;

async fn verify(
    open: impl FnOnce(String, Size) -> Result<Box<dyn Host>>,
    blocked: bool,
) -> Result<()> {
    let site = Probe::start().await?;
    let (id, url) = site.filter_page();
    let tab = open(url, Size::new(480, 720))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let counters = loop {
        if let Some(message) = tab.error() {
            bail!("{message}");
        }
        let current = site.filter_counters(id).unwrap();
        if current.worker_result != 0 {
            break current;
        }
        ensure!(Instant::now() < deadline, "Incomplete check {current:?}");
        drop(tab.events());
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    eprintln!("First page {counters:?}");
    let count = u32::from(!blocked);
    ensure!(counters.page == 1 && counters.ready == 1 && counters.control == 1);
    ensure!(counters.redirect == 1 && counters.direct == count && counters.redirected == count);
    ensure!(counters.worker_error == 0 && counters.worker_result == 1 && counters.worker_done == 1);
    ensure!(counters.worker_control == 1 && counters.worker_redirect == 1);
    ensure!(counters.worker_direct == count && counters.worker_redirected == count);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Chromium without filtering, followed by Gecko with the stock extension"]
async fn first_page() -> Result<()> {
    verify(
        |url, size| browse(env::var("MELLOW_CEF_OSR")?.into(), url, size, false),
        false,
    )
    .await?;
    verify(
        |url, size| mellow_host::browse_gecko(env::var("MELLOW_GECKO")?.into(), url, size),
        true,
    )
    .await
}

#[cfg(all(any(target_os = "linux", windows), feature = "extension-tests"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a separate CEF build with uBlock Origin"]
async fn chromium_extension() -> Result<()> {
    let mut data = mellow_host::SiteData::default();
    verify(
        |url, size| data.chromium_ubo(env::var("MELLOW_CEF_UBO")?.into(), url, size),
        true,
    )
    .await
}
