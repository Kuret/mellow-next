//! A release check for OS restrictions on a synthetic page, separate from
//! ordinary engine functionality. Unknown results must never count as a pass.
#![cfg(any(windows, target_os = "linux"))]

mod support;
use anyhow::{Context, Result, ensure};
use mellow_host::{Host, RendererStatus, SiteData, Size, WebEvent};
use mellow_probe::Probe;
use std::time::{Duration, Instant};

async fn inspect(host: &dyn Host) -> Result<RendererStatus> {
    let start = Instant::now();
    let mut loaded = false;
    loop {
        if let Some(reason) = host.error() {
            anyhow::bail!(reason);
        }
        for event in host.events() {
            match event {
                WebEvent::Title { title, .. } if title == "Trail" => loaded = true,
                WebEvent::RendererProcess(_) => {
                    anyhow::bail!("The renderer process ID reached the UI.")
                }
                _ => {}
            }
        }
        if loaded && let Some(status) = host.renderer_status() {
            ensure!(host.renderer_status() == Some(status));
            return Ok(status);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(30),
            "No renderer observation."
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
#[ignore = "requires packaged browser engines and native process restrictions"]
async fn renderer_restrictions() -> Result<()> {
    support::seed();
    let site = Probe::start().await?;
    let size = Size::new(720, 460);
    let mut failures = Vec::new();
    for (name, binary) in [
        (
            "Chromium",
            mellow_host::chromium().context("Chromium missing")?.path,
        ),
        (
            "Gecko",
            mellow_host::gecko_helper().context("Gecko missing")?,
        ),
    ]
    .into_iter()
    .chain(
        [
            #[cfg(target_os = "linux")]
            mellow_host::webkit_helper().map(|b| ("WebKit", b)),
            None,
        ]
        .into_iter()
        .flatten(),
    ) {
        let mut profile = SiteData::default();
        let host = match name {
            "Chromium" => {
                let chromium = mellow_host::chromium().context("Chromium missing")?;
                profile.open_chromium(&chromium, site.wheel(), size)?
            }
            "Gecko" => profile.gecko(binary, site.wheel(), size)?,
            #[cfg(target_os = "linux")]
            "WebKit" => profile.webkit(binary, site.wheel(), size, true)?,
            _ => unreachable!(),
        };
        let observed = inspect(&*host).await;
        println!("{name}: {observed:?}");
        if !matches!(observed, Ok(status) if status.has_baseline_restrictions()) {
            failures.push(name);
        }
        drop(host);
        drop(profile.retire());
    }
    ensure!(
        failures.is_empty(),
        "Missing renderer restrictions for {failures:?}."
    );
    Ok(())
}
