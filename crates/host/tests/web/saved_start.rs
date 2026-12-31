//! Compare Gecko starts from site data saved after a brief first visit and
//! after 75 seconds of use. Each pair reopens both stores back to back.
//! Report the times without judging them. Only filtering, a missed deadline
//! or an unclean stop can fail the test.
use super::*;
use mellow_host::SiteData;
use mellow_sites::{Engine, Store};
use std::{net::UdpSocket, sync::mpsc};

const PAIRS: usize = 4;
const REOPENS: usize = 3;
const LONG_USE: Duration = Duration::from_secs(75);
const PAGE_LIMIT: Duration = Duration::from_secs(30);
// The supervisor kills a helper that is still saving after five seconds.
// Reaching this limit therefore means the stop was not clean.
const STOP_LIMIT: Duration = Duration::from_secs(5);

const AD: &str = "/ads/cbr.js";
const FILTERED: &str = "ordinary blocked hidden";
const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Checking</title>
<link rel=icon href=data:,>
<style>body{margin:0;background:#1470d0}</style>
<div id=slot class=ad-slot>Sample ad</div>
<script src=/ordinary.js></script>
<script src=/ads/cbr.js></script>
<script>
setInterval(() => {
  const label = [
    window.ordinary ? "ordinary" : "missing",
    window.promoted ? "allowed" : "blocked",
    getComputedStyle(slot).display === "none" ? "hidden" : "visible",
  ].join(" ");
  if (document.title !== label) document.title = label;
}, 20);
</script>"#;

/// Milliseconds since the launch.
struct Start {
    request: f64,
    frame: f64,
}

fn visit(
    origin: &mut test_origin::Origin,
    store: &Store,
    path: &str,
    stay: Duration,
) -> Result<Start> {
    // EasyList turns generic cosmetic rules off on 127.0.0.1.
    let url = format!("http://rules.localhost:{}{path}", origin.port()?);
    let binary = env::var("MELLOW_GECKO")?.into();
    let start = Instant::now();
    let ms = || start.elapsed().as_secs_f64() * 1000.;
    let mut profile = SiteData::saved(store.clone());
    let host = profile.gecko(binary, url, Size::new(720, 460))?;
    let (mut requested, mut painted) = (None, None);
    let (mut filtered, mut counted) = (false, false);
    let times = loop {
        while let Some(request) = origin.poll()? {
            let (mime, body) = match request.path.as_str() {
                AD => bail!("The ad request reached the test origin."),
                "/ordinary.js" => ("text/javascript", "window.ordinary=true"),
                other if other == path => {
                    ensure!(requested.replace(ms()).is_none(), "{path} loaded twice.");
                    ("text/html", PAGE)
                }
                _ => ("text/plain", ""),
            };
            request.serve(mime, body)?;
        }
        if let Some(frame) = host.take_frame()
            && frame.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff])
        {
            painted.get_or_insert_with(ms);
        }
        for event in host.events() {
            match event {
                E::Title { title, .. } => filtered |= title == FILTERED,
                E::Protection {
                    enabled: true,
                    badge,
                    ..
                } => counted |= badge.parse::<u32>().is_ok_and(|n| n > 0),
                E::Failure { code, .. } => bail!("{path} failed with code {code}."),
                _ => {}
            }
        }
        if let Some(reason) = host.error() {
            bail!("{path}: {reason}");
        }
        let ready = requested.zip(painted).filter(|_| filtered && counted);
        if let Some((request, frame)) = ready
            && start.elapsed() >= stay
        {
            break Start { request, frame };
        }
        ensure!(
            ready.is_some() || start.elapsed() < PAGE_LIMIT,
            "{path} timed out. request={requested:?} frame={painted:?} filtered={filtered} counted={counted}"
        );
        thread::sleep(Duration::from_millis(if ready.is_some() { 20 } else { 1 }));
    };
    ensure!(host.uses_saved_site_data(), "Expected the saved profile.");
    drop(host);

    // Dropping the profile joins its supervisor, so bound that wait too.
    let retired = profile.retire();
    let (done, stopped) = mpsc::channel();
    thread::spawn(move || {
        drop(retired);
        let _ = done.send(());
    });
    ensure!(
        stopped.recv_timeout(STOP_LIMIT).is_ok(),
        "Gecko did not stop cleanly after visiting {path}."
    );
    drop(store.claim(Engine::Gecko)?);
    while let Some(request) = origin.poll()? {
        ensure!(
            request.path != AD,
            "The ad request reached the test origin."
        );
    }
    Ok(times)
}

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<_> = values.collect();
    values.sort_by(f64::total_cmp);
    let n = values.len();
    (values[(n - 1) / 2] + values[n / 2]) / 2.
}

#[test]
#[ignore = "Requires Gecko with the signed uBlock Origin extension in a network namespace with only loopback"]
fn gecko_saved_start() -> Result<()> {
    // A filter list update during the long visit would skew the comparison.
    // Connecting a UDP socket only looks up a route. It sends no packet.
    ensure!(
        UdpSocket::bind("0.0.0.0:0")?
            .connect("192.0.2.1:9")
            .is_err(),
        "Run this test in a network namespace with only loopback."
    );
    let mut origin = test_origin::Origin::new()?;
    let dir = tempfile::tempdir()?;
    let reserve = || Store::reserve(dir.path(), mellow_model::Id::new_v4());
    let mut visits = 0;
    let mut open = |store: &Store, stay| {
        visits += 1;
        visit(&mut origin, store, &format!("/page/{visits}"), stay)
    };
    // Read the helper from disk once before timing anything.
    open(&reserve()?, Duration::ZERO)?;

    let mut samples = Vec::new();
    println!("pair,reopen,first_use,request_ms,page_frame_ms");
    for pair in 1..=PAIRS {
        let (brief, long) = (reserve()?, reserve()?);
        open(&brief, Duration::ZERO)?;
        open(&long, LONG_USE)?;
        for reopen in 1..=REOPENS {
            // Alternate the order so drift affects both sides equally.
            let (a, b) = if (pair + reopen).is_multiple_of(2) {
                let a = open(&brief, Duration::ZERO)?;
                (a, open(&long, Duration::ZERO)?)
            } else {
                let b = open(&long, Duration::ZERO)?;
                (open(&brief, Duration::ZERO)?, b)
            };
            for (name, s) in [("brief", &a), ("75s", &b)] {
                println!("{pair},{reopen},{name},{:.1},{:.1}", s.request, s.frame);
            }
            samples.push((a, b));
        }
    }
    let report = |name: &str, value: fn(&Start) -> f64| {
        println!(
            "Median {name}: after brief first visit {:.1} ms, after 75s first visit {:.1} ms, paired change {:+.1} ms (n={})",
            median(samples.iter().map(|(a, _)| value(a))),
            median(samples.iter().map(|(_, b)| value(b))),
            median(samples.iter().map(|(a, b)| value(b) - value(a))),
            samples.len()
        );
    };
    report("request", |s| s.request);
    report("page frame", |s| s.frame);
    Ok(())
}
