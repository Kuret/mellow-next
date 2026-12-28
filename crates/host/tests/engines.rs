use anyhow::{Result, bail, ensure};
use mellow_host::{Engine, Frame, Host, Input, Mode, Size, launch};
use mellow_probe::Probe;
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

async fn wait_for(host: &dyn Host, mut test: impl FnMut() -> bool) -> Result<()> {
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

fn check_worker(c: mellow_probe::Counters, requests: u32, filtered: bool) -> Result<()> {
    ensure!(c.worker_error == 0 && c.worker_done == requests && c.worker_result == requests);
    ensure!(c.worker_control == requests && c.worker_redirect == requests);
    let expected_hits = if filtered { 0 } else { requests };
    ensure!(c.worker_direct == expected_hits && c.worker_redirected == expected_hits);
    Ok(())
}

async fn load(
    mode: Mode,
    probe: &Probe,
    isolated: bool,
) -> Result<(Box<dyn Host>, impl Fn() -> mellow_probe::Counters + '_)> {
    let path = match mode {
        #[cfg(target_os = "linux")]
        Mode::LadybirdProbe(_) => "MELLOW_LADYBIRD",
        Mode::Offscreen { .. } => "MELLOW_CEF_OSR",
        Mode::Wayland(Engine::Gecko) => "MELLOW_FIREFOX",
        Mode::Wayland(_) => "MELLOW_CEF",
    };
    let (id, url) = probe.open(isolated);
    let counters = move || probe.counters(id).unwrap();
    let mut host = launch(mode, env::var(path)?.into(), url, Size::new(480, 760))?;
    let mut hit = None;
    let started = Instant::now();
    let r = wait_for(&*host, || {
        if let Some(frame) = host.take_frame() {
            hit = button(&frame);
        }
        hit.is_some() && counters().ready > 0 && counters().video > 0
    })
    .await;
    eprintln!("{mode:?} {:?} {hit:?} {:?}", started.elapsed(), counters());
    r?;
    let (x, y) = hit.unwrap();
    sleep(Duration::from_millis(450)).await;
    host.send(Input::Motion(x, y));
    sleep(Duration::from_millis(150)).await;
    host.send(Input::Button(0x110, true));
    sleep(Duration::from_millis(100)).await;
    host.send(Input::Button(0x110, false));
    let r = wait_for(&*host, || counters().clicks == 1).await;
    eprintln!("{mode:?} post-click {:?}", counters());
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
    wait_for(&*host, || counters().keystrokes == 1).await?;
    wait_for(&*host, || counters().worker_result > 0).await?;
    eprintln!("{mode:?} worker results {:?}", counters());
    let filtered = matches!(mode, Mode::Offscreen { filtering: true });
    check_worker(counters(), 1, filtered)?;
    eprintln!("{mode:?} accepted keyboard input.");
    Ok((host, counters))
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires disposable Firefox and CEF test binaries"]
async fn simultaneous_engines() -> Result<()> {
    let probe = Probe::start().await?;
    let (gecko, cef) = tokio::join!(
        load(Mode::Wayland(Engine::Gecko), &probe, false),
        load(Mode::Wayland(Engine::Chromium), &probe, false)
    );
    let (gecko, _) = gecko?;
    let (mut cef, _) = cef?;
    gecko.freeze(true);
    sleep(Duration::from_millis(300)).await;
    gecko.take_frame();
    let next = Size::new(430, 720);
    cef.send(Input::Resize(next));
    wait_for(&*cef, || {
        cef.take_frame()
            .is_some_and(|frame| frame.size == next && button(&frame).is_some())
    })
    .await?;
    ensure!(
        gecko.take_frame().is_none(),
        "The frozen pane still delivered frames."
    );
    gecko.freeze(false);
    wait_for(&*gecko, || gecko.take_frame().is_some()).await?;
    drop(cef);
    wait_for(&*gecko, || gecko.take_frame().is_some()).await?;
    drop(gecko);
    Ok(())
}
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Firefox with a signed uBlock Origin test policy"]
async fn full_ubo() -> Result<()> {
    let probe = Probe::start().await?;
    let (id, url) = probe.guarded();
    let mut gecko = launch(
        Mode::Wayland(Engine::Gecko),
        env::var("MELLOW_FIREFOX_UBO")?.into(),
        url,
        Size::new(480, 760),
    )?;
    let counts = || probe.counters(id).unwrap();
    wait_for(&*gecko, || counts().ready > 0).await?;
    wait_for(&*gecko, || counts().cosmetic >= 1).await?;
    wait_for(&*gecko, || counts().worker_result > 0).await?;
    let initial = counts();
    eprintln!("First measured page {initial:?}");
    check_worker(initial, 1, true)?;
    ensure!(
        initial.control == 1
            && initial.redirect > 0
            && initial.direct == 0
            && initial.redirected == 0
            && initial.stored == 1
    );
    gecko.send(Input::Key(63, true));
    gecko.send(Input::Key(63, false));
    wait_for(&*gecko, || counts().ready > initial.ready).await?;
    wait_for(&*gecko, || counts().cosmetic > initial.cosmetic).await?;
    wait_for(&*gecko, || counts().worker_result > initial.worker_result).await?;
    let final_count = counts();
    eprintln!("Next request {final_count:?}");
    check_worker(final_count, 2, true)?;
    ensure!(final_count.control > initial.control && final_count.redirect > initial.redirect);
    ensure!(final_count.direct == initial.direct && final_count.redirected == initial.redirected);
    ensure!(final_count.cosmetic > initial.cosmetic);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the bundled CEF helper"]
async fn offscreen_chromium() -> Result<()> {
    let probe = Probe::start().await?;
    let (a, b) = tokio::join!(
        load(Mode::Offscreen { filtering: true }, &probe, false),
        load(Mode::Offscreen { filtering: false }, &probe, true)
    );
    let (mut filtered, counts) = a?;
    let (plain, baseline) = b?;
    ensure!(
        baseline().direct > 0
            && baseline().redirect > 0
            && baseline().redirected > 0
            && baseline().cosmetic == 0
    );
    ensure!(
        counts().control > 0
            && counts().direct == 0
            && counts().redirect > 0
            && counts().redirected == 0
    );
    wait_for(&*filtered, || counts().cosmetic >= 1).await?;
    drop(plain);
    let next = Size::new(390, 640);
    filtered.send(Input::Resize(next));
    wait_for(&*filtered, || {
        filtered
            .take_frame()
            .is_some_and(|f| f.size == next && button(&f).is_some())
    })
    .await?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the Ladybird lab build in a private loopback namespace"]
async fn ladybird_probe() -> Result<()> {
    let probe = Probe::start().await?;
    let binary = std::path::PathBuf::from(env::var("MELLOW_LADYBIRD")?);
    let mode = Mode::LadybirdProbe(mellow_host::LadybirdFilter::Off);
    let start = Size::new(480, 760);
    ensure!(launch(mode, binary.clone(), "https://example.com".into(), start).is_err());
    let (id, url) = probe.open(false);
    let counters = || probe.counters(id).unwrap();
    let mut host = launch(mode, binary, url, start)?;
    let mut hit = None;
    let loaded = wait_for(&*host, || {
        if let Some(frame) = host.take_frame() {
            hit = button(&frame);
        }
        hit.is_some() && counters().ready > 0
    })
    .await;
    eprintln!("First Ladybird frame {hit:?} {:?}", counters());
    loaded?;
    let (x, y) = hit.unwrap();
    for offset in [0., 64.] {
        host.send(Input::Motion(x, y + offset));
        host.send(Input::Button(0x110, true));
        host.send(Input::Button(0x110, false));
        if offset == 0. {
            wait_for(&*host, || counters().clicks == 1).await?;
        }
    }
    host.send(Input::Key(30, true));
    host.send(Input::Key(30, false));
    wait_for(&*host, || counters().keystrokes == 1).await?;
    let smaller = Size::new(420, 400);
    host.send(Input::Resize(smaller));
    let mut before = 0.;
    wait_for(&*host, || {
        let Some(frame) = host.take_frame().filter(|f| f.size == smaller) else {
            return false;
        };
        let Some((_, top)) = button(&frame) else {
            return false;
        };
        before = top;
        true
    })
    .await?;
    host.send(Input::Motion(80., 115.));
    host.send(Input::Scroll(0., 60.));
    wait_for(&*host, || {
        host.take_frame()
            .and_then(|frame| button(&frame))
            .is_some_and(|(_, top)| top + 8. < before)
    })
    .await?;
    eprintln!("Ladybird page after input {:?}", counters());
    ensure!(counters().leaks == 0 && counters().control == 1);
    drop(host);
    ensure!(mellow_host::wait_for_renderers(Duration::from_secs(5)));
    Ok(())
}
#[cfg(target_os = "linux")]
async fn ladybird_filter_trial(filter: mellow_host::LadybirdFilter) -> Result<()> {
    use mellow_host::LadybirdFilter;
    let probe = Probe::start().await?;
    let (id, url) = probe.open(false);
    let host = launch(
        Mode::LadybirdProbe(filter),
        env::var("MELLOW_LADYBIRD")?.into(),
        url,
        Size::new(480, 760),
    )?;
    let counts = || probe.counters(id).unwrap();
    let result = wait_for(&*host, || {
        counts().worker_result > 0 && counts().ready > 0 && counts().video > 0
    })
    .await;
    eprintln!("Ladybird {filter:?} {:?}", counts());
    result?;
    let current = counts();
    let filtered = filter != LadybirdFilter::Off;
    ensure!(
        current.leaks == 0 && current.stored == 1 && current.control == 1 && current.redirect > 0
    );
    ensure!((current.direct == 0) == filtered && (current.redirected == 0) == filtered);
    check_worker(current, 1, filtered)?;
    // The test marker can be set only by the signed extension. A native
    // filter match alone must never pass the extension check.
    ensure!(current.scriptlet == u32::from(filter == LadybirdFilter::Ublock));
    if filtered {
        wait_for(&*host, || counts().cosmetic > 0).await?;
    } else {
        ensure!(current.cosmetic == 0);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the Ladybird lab build in a private loopback namespace"]
async fn ladybird_native() -> Result<()> {
    ladybird_filter_trial(mellow_host::LadybirdFilter::Native).await
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the Ladybird lab build in a private loopback namespace"]
async fn ladybird_unfiltered() -> Result<()> {
    ladybird_filter_trial(mellow_host::LadybirdFilter::Off).await
}
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the verified Firefox XPI in a private loopback namespace"]
async fn ladybird_ublock() -> Result<()> {
    ladybird_filter_trial(mellow_host::LadybirdFilter::Ublock).await
}
