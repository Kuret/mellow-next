use super::*;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the Ladybird lab build in a private loopback namespace"]
async fn ladybird_native() -> Result<()> {
    ladybird_filter_trial(mellow_host::LadybirdFilter::Native).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the Ladybird lab build in a private loopback namespace"]
async fn ladybird_unfiltered() -> Result<()> {
    ladybird_filter_trial(mellow_host::LadybirdFilter::Off).await
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the verified Firefox XPI in a private loopback namespace"]
async fn ladybird_ublock() -> Result<()> {
    ladybird_filter_trial(mellow_host::LadybirdFilter::Ublock).await
}
