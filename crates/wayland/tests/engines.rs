#![cfg(target_os = "linux")]
use anyhow::{Result, bail, ensure};
use mellow_probe::Probe;
use mellow_wayland::{Engine, Frame, Host, Input, Size};
use std::{
    env,
    time::{Duration, Instant},
};
use tokio::time::sleep;

fn button(frame: &Frame) -> Option<(f64, f64)> {
    // Match the broad green band of the real page, independent of font metrics.
    let width = frame.size.width() as usize;
    let top = frame.pixels.chunks_exact(width * 4).position(|row| {
        row.as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| {
                pixel[1] > 75 && pixel[1] < 105 && pixel[0] > 57 && pixel[0] < 90 && pixel[2] < 50
            })
            .count()
            > width / 2
    })?;
    Some((width as f64 / 2., top as f64 + 20.))
}

async fn wait_for(host: &Host, mut test: impl FnMut() -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(message) = host.error() {
            bail!("{message}")
        }
        if test() {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "The engine check timed out.");
        sleep(Duration::from_millis(20)).await;
    }
}

async fn load(
    engine: Engine,
    probe: &Probe,
    isolated: bool,
) -> Result<(Host, impl Fn() -> mellow_probe::Counters + '_)> {
    let path = if engine == Engine::Gecko {
        "MELLOW_FIREFOX"
    } else {
        "MELLOW_CEF"
    };
    let (id, url) = probe.open(isolated);
    let counters = move || probe.counters(id).unwrap();
    let mut host = Host::launch(engine, env::var(path)?.into(), url, Size::new(480, 760))?;
    let mut hit = None;
    let started = Instant::now();
    let r = wait_for(&host, || {
        if let Some(frame) = host.take_frame() {
            hit = button(&frame);
        }
        hit.is_some() && counters().ready > 0 && counters().video > 0
    })
    .await;
    eprintln!(
        "{engine:?} {:?} {hit:?} {:?}",
        started.elapsed(),
        counters()
    );
    r?;
    let (x, y) = hit.unwrap();
    sleep(Duration::from_millis(450)).await;
    host.send(Input::Motion(x, y));
    sleep(Duration::from_millis(150)).await;
    host.send(Input::Button(0x110, true));
    sleep(Duration::from_millis(100)).await;
    host.send(Input::Button(0x110, false));
    let r = wait_for(&host, || counters().clicks == 1).await;
    eprintln!("{engine:?} post-click {:?}", counters());
    r?;
    ensure!(counters().leaks == 0 && counters().control == 1 && counters().stored == 1);
    host.send(Input::Motion(x, y + 64.));
    sleep(Duration::from_millis(70)).await;
    host.send(Input::Button(0x110, true));
    sleep(Duration::from_millis(50)).await;
    host.send(Input::Button(0x110, false));
    sleep(Duration::from_millis(150)).await;
    host.send(Input::Key(30, true));
    host.send(Input::Key(30, false));
    wait_for(&host, || counters().keystrokes == 1).await?;
    eprintln!("{engine:?} accepted keyboard input.");
    Ok((host, counters))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires disposable Firefox and CEF test binaries"]
async fn simultaneous_engines() -> Result<()> {
    let probe = Probe::start().await?;
    let (gecko, cef) = tokio::join!(
        load(Engine::Gecko, &probe, false),
        load(Engine::Chromium, &probe, false)
    );
    let (gecko, _) = gecko?;
    let (mut cef, _) = cef?;
    gecko.freeze(true);
    sleep(Duration::from_millis(300)).await;
    gecko.take_frame();
    let next = Size::new(430, 720);
    cef.send(Input::Resize(next));
    wait_for(&cef, || {
        cef.take_frame()
            .is_some_and(|frame| frame.size == next && button(&frame).is_some())
    })
    .await?;
    ensure!(
        gecko.take_frame().is_none(),
        "The frozen pane still delivered frames."
    );
    gecko.freeze(false);
    wait_for(&gecko, || gecko.take_frame().is_some()).await?;
    drop(cef);
    wait_for(&gecko, || gecko.take_frame().is_some()).await?;
    drop(gecko);
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Firefox with a signed uBlock Origin test policy"]
async fn full_ubo() -> Result<()> {
    let probe = Probe::start().await?;
    let (id, url) = probe.guarded();
    let mut gecko = Host::launch(
        Engine::Gecko,
        env::var("MELLOW_FIREFOX_UBO")?.into(),
        url,
        Size::new(480, 760),
    )?;
    let counts = || probe.counters(id).unwrap();
    wait_for(&gecko, || counts().ready > 0).await?;
    wait_for(&gecko, || counts().cosmetic >= 1).await?;
    let initial = counts();
    eprintln!("First measured page {initial:?}");
    ensure!(
        initial.control == 1
            && initial.redirect > 0
            && initial.direct == 0
            && initial.redirected == 0
            && initial.stored == 1
    );
    gecko.send(Input::Key(63, true));
    gecko.send(Input::Key(63, false));
    wait_for(&gecko, || counts().ready > initial.ready).await?;
    wait_for(&gecko, || counts().cosmetic > initial.cosmetic).await?;
    let final_count = counts();
    eprintln!("Next request {final_count:?}");
    ensure!(final_count.control > initial.control && final_count.redirect > initial.redirect);
    ensure!(final_count.direct == initial.direct && final_count.redirected == initial.redirected);
    ensure!(final_count.cosmetic > initial.cosmetic);
    Ok(())
}
