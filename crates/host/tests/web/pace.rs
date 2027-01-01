//! Compare how both engines move, at the boundary where the window takes
//! its frames. Every frame shows its own scroll position in a colored
//! ruler, so a repeated or late image cannot count as motion.
use super::*;
use anyhow::Context;

const ROW: f64 = 16.;
const LENGTH: usize = 60_000;
const TICK: Duration = Duration::from_micros(400);

/// No longer than its ruler in a narrow pane either. Otherwise the engines
/// have pages of another length, and the same place has two numbers.
fn short(images: bool) -> String {
    let field = "<textarea id=field></textarea>";
    let open = format!("{field}<div class=short style=height:{LENGTH}px>");
    String::from_utf8(page(images, "", ""))
        .unwrap()
        .replace(field, &open)
        .replace("<script>", "</div><script>")
}

/// The same text in a list of its own, on a page that doesn't scroll.
fn list() -> String {
    short(false)
        .replace("<div id=ruler>", "<div id=list><div id=ruler>")
        .replace("<script>", "</div><script>")
        .replace(
            "</style>",
            "body{margin:0;height:100vh;overflow:hidden}\
             #list{position:relative;height:100vh;overflow-y:auto;padding-left:320px;box-sizing:border-box}</style>",
        )
}

fn page(images: bool, query: &str, script: &str) -> Vec<u8> {
    let mut ruler = String::new();
    for i in 0..LENGTH / ROW as usize {
        ruler += &format!("<i style=background:rgb(165,{},{})></i>", i >> 8, i & 255);
    }
    let body = if images {
        (0..540)
            .map(|i| {
                format!(
                    "<figure><img src=/pace-photo?{}><figcaption>Lake {i}</figcaption></figure>",
                    i % 24
                )
            })
            .collect::<String>()
    } else {
        let words = "Terns follow the ferry out past the breakwater and turn back near \
            the outer light, where the water runs <a href=/second>cold and green</a> over \
            the shelf. The <b>keeper</b> logs each crossing in <code>pencil</code> by hand. ";
        (0..900)
            .map(|i| format!("<h3>Crossing {i}</h3><p>{}</p>", words.repeat(3)))
            .collect::<String>()
    };
    // Each visit can choose the color of the marker, to tell it from the last.
    let shade = query.parse::<u8>().unwrap_or(10);
    format!(
        r#"<!doctype html><meta charset=utf-8><title>Loading</title>
        <style>body{{margin:0 0 0 320px;font:16px/1.5 sans-serif;height:{LENGTH}px;overflow-x:hidden}}
        .short{{overflow:clip}}
        p{{max-width:70em}} #ruler{{position:absolute;left:0;top:0;width:24px}}
        i{{display:block;height:{ROW}px}}
        #mark,#field{{position:fixed;left:40px;width:200px;height:80px;box-sizing:border-box}}
        #mark{{top:20px;background:rgb({shade},200,40)}} #field{{top:120px}}
        figure{{display:inline-block;width:30%;margin:1%;box-shadow:0 3px 12px #0006;border-radius:14px;overflow:hidden}}
        img{{width:100%;height:300px;object-fit:cover;display:block}}</style>
        <div id=ruler>{ruler}</div><div id=mark></div><textarea id=field></textarea>{body}
        <script>let on=0;const flip=()=>{{mark.style.background=(on^=1)?'rgb(20,30,220)':'rgb({shade},200,40)'}};
        ruler.onclick=e=>document.title='row '+[...ruler.children].indexOf(e.target);
        mark.onmousedown=flip;field.oninput=flip;onload=()=>document.title='Ready';{script}</script>"#
    )
    .into_bytes()
}

pub(super) fn respond(path: &str) -> Option<(&'static str, Vec<u8>)> {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let html = "text/html; charset=utf-8";
    Some(match path {
        "/pace-text" => (html, page(false, query, "")),
        "/pace-reach" => (
            html,
            b"<!doctype html><title>Ready</title><style>body{margin:0;width:6000px;height:6000px}</style>\
              <script>onscroll=()=>document.title='at '+Math.round(scrollX)+' '+Math.round(scrollY)</script>"
                .to_vec(),
        ),
        "/pace-images" => (html, page(true, query, "")),
        "/pace-list" => (html, list().into_bytes()),
        // A tenth longer in Gecko, with the same ruler.
        "/pace-longer" => (
            html,
            short(false)
                .replace(
                    "</style>",
                    "@supports (-moz-appearance:none){body::after{content:'';display:block;height:6000px}}</style>",
                )
                .into_bytes(),
        ),
        "/pace-short-text" => (html, short(false).into_bytes()),
        "/pace-short-images" => (html, short(true).into_bytes()),
        // Scripts that keep the page's own thread busy, 45 of every 60 ms.
        "/pace-busy" => (
            html,
            page(
                false,
                query,
                "setInterval(()=>{for(const t=performance.now();performance.now()-t<45;);},60)",
            ),
        ),
        "/pace-stuck" => (
            html,
            page(
                false,
                query,
                "setTimeout(()=>{for(const t=performance.now();performance.now()-t<2500;);},600)",
            ),
        ),
        "/pace-worker" => (html, WORKER.to_vec()),
        "/pace-photo" => (
            "image/jpeg",
            include_bytes!("../../../../artwork/stillwater.jpg").to_vec(),
        ),
        _ => return None,
    })
}

/// Rests for five seconds. Then a worker draws on its own, without a word to
/// the page or a paint that the page could announce.
const WORKER: &[u8] = br#"<!doctype html><title>Loading</title>
<style>body{margin:0;background:#1470d0}canvas{display:block}</style>
<canvas id=view width=400 height=300></canvas><script>
const code=`onmessage=e=>{const c=e.data.getContext('2d');let n=0;
  c.fillStyle='rgb(20,112,208)';c.fillRect(0,0,400,300);
  setTimeout(()=>{const f=()=>{n=(n+1)%200;c.fillStyle='rgb(220,'+n+',30)';c.fillRect(0,0,400,300);requestAnimationFrame(f)};f()},5000)}`;
const worker=new Worker(URL.createObjectURL(new Blob([code])));
const canvas=view.transferControlToOffscreen();worker.postMessage(canvas,[canvas]);
onload=()=>document.title='Ready'</script>"#;

type Pixel = [u8; 4];
fn at(frame: &mellow_host::Frame, x: f64, y: f64) -> Pixel {
    let i = (y as usize * frame.size.width() as usize + x as usize) * 4;
    frame.pixels[i..i + 4].try_into().unwrap()
}

/// The scroll position in CSS pixels, from the first complete ruler row.
fn position(frame: &mellow_host::Frame, scale: f64) -> Option<f64> {
    let row = |y: usize| {
        let [b, g, r, _] = at(frame, 12. * scale, y as f64);
        (r == 165).then_some(usize::from(g) << 8 | usize::from(b))
    };
    let first = row(0)?;
    let edge = (1..(3. * ROW * scale) as usize).find(|&y| row(y) == Some(first + 1))?;
    Some((first + 1) as f64 * ROW - edge as f64 / scale)
}

fn percentile(values: &mut [f64], percent: usize) -> f64 {
    values.sort_by(f64::total_cmp);
    let last = values.len().saturating_sub(1);
    values
        .get(last * percent / 100)
        .copied()
        .unwrap_or(f64::NAN)
}

fn ms(value: Duration) -> f64 {
    value.as_secs_f64() * 1000.
}

/// CPU time of the whole control group, including every renderer process.
/// The runner starts this test in its own scope and names that scope here.
struct Cpu(Option<u64>, Instant);
impl Cpu {
    fn read() -> Option<u64> {
        let text = std::fs::read_to_string(env::var_os("MELLOW_PACE_CPU")?).ok()?;
        text.lines()
            .find_map(|line| line.strip_prefix("usage_usec "))?
            .parse()
            .ok()
    }
    fn start() -> Self {
        Self(Self::read(), Instant::now())
    }
    /// Milliseconds of CPU time for each second of real time.
    fn stop(self) -> f64 {
        let used = self
            .0
            .zip(Self::read())
            .map(|(a, b)| (b - a) as f64 / 1000.);
        used.unwrap_or(f64::NAN) / self.1.elapsed().as_secs_f64()
    }
}

struct Run {
    tab: Tab,
    scale: f64,
}

impl Run {
    fn frame(&mut self) -> Result<Option<mellow_host::Frame>> {
        if let Some(reason) = self.tab.host.error() {
            bail!("{reason}");
        }
        Ok(self.tab.host.take_frame())
    }

    #[track_caller]
    fn until(&mut self, check: impl Fn(&mellow_host::Frame) -> bool) -> Result<Duration> {
        let start = Instant::now();
        let caller = std::panic::Location::caller();
        while start.elapsed() < Duration::from_secs(20) {
            if self.frame()?.is_some_and(|frame| check(&frame)) {
                return Ok(start.elapsed());
            }
            thread::sleep(TICK);
        }
        bail!("No matching frame at {caller}")
    }

    fn marker(scale: f64, color: Pixel) -> impl Fn(&mellow_host::Frame) -> bool {
        move |frame| at(frame, 100. * scale, 60. * scale) == color
    }

    /// Send the same distance every `every` and follow the page.
    fn scroll(&mut self, name: &str, wheel: bool, every: Duration, step: f64) -> Result<()> {
        self.tab.host.send(Input::Motion(900., 500.));
        thread::sleep(Duration::from_millis(400));
        let origin = loop {
            // Nudge an idle page to learn where it is.
            self.tab.host.send(Input::Scroll(0., 16.));
            thread::sleep(Duration::from_millis(700));
            let mut last = None;
            while let Some(frame) = self.frame()? {
                last = position(&frame, self.scale);
            }
            if let Some(last) = last {
                break last;
            }
        };
        let seconds = env::var("MELLOW_PACE_SECONDS").map_or(Ok(4.), |v| v.parse())?;
        let cpu = Cpu::start();
        let start = Instant::now();
        let mut sent = Vec::<Instant>::new();
        let mut seen = Vec::<(Instant, f64)>::new();
        let mut frames = 0;
        while start.elapsed().as_secs_f64() < seconds {
            while start.elapsed() >= every * sent.len() as u32 {
                self.tab.host.send(if wheel {
                    Input::Wheel(0., step)
                } else {
                    Input::Scroll(0., step)
                });
                sent.push(Instant::now());
            }
            if let Some(frame) = self.frame()? {
                frames += 1;
                let now = Instant::now();
                if let Some(y) = position(&frame, self.scale)
                    && seen.last().is_none_or(|(_, last)| (y - last).abs() > 0.4)
                {
                    seen.push((now, y));
                }
            }
            thread::sleep(TICK);
        }
        let cpu = cpu.stop();
        ensure!(seen.len() > 3, "The page did not scroll in {name}.");
        let mut gaps = seen
            .windows(2)
            .map(|pair| ms(pair[1].0 - pair[0].0))
            .collect::<Vec<_>>();
        let mut steps = seen.windows(2).map(|p| p[1].1 - p[0].1).collect::<Vec<_>>();
        // How long ago did the newest distance in this image leave the shell?
        let mut ages = seen
            .iter()
            .filter_map(|(when, y)| {
                let n = ((y - origin) / step - 0.01).ceil() as usize;
                let from = *sent.get(n.checked_sub(1)?)?;
                (*when >= from).then(|| ms(*when - from))
            })
            .collect::<Vec<_>>();
        println!(
            "PACE {name:<16} {:6.1} fps | gap p50 {:5.1} p95 {:5.1} p99 {:5.1} max {:5.1} ms | step p95 {:5.1} px | lag p50 {:5.1} p95 {:5.1} ms | {frames} frames | {cpu:5.0} ms CPU/s",
            gaps.len() as f64 / (seen.last().unwrap().0 - seen[0].0).as_secs_f64(),
            percentile(&mut gaps, 50),
            percentile(&mut gaps, 95),
            percentile(&mut gaps, 99),
            percentile(&mut gaps, 100),
            percentile(&mut steps, 95),
            percentile(&mut ages, 50),
            percentile(&mut ages, 95),
        );
        Ok(())
    }

    fn report(name: &str, mut times: Vec<f64>) {
        if times.is_empty() {
            return;
        }
        println!(
            "PACE {name:<16} p50 {:6.1} p95 {:6.1} max {:6.1} ms | {} samples",
            percentile(&mut times, 50),
            percentile(&mut times, 95),
            percentile(&mut times, 100),
            times.len()
        );
    }

    /// Alternate between two marker colors, off the beat of any frame timer.
    fn respond(&mut self, name: &str, mut act: impl FnMut(&mut Tab)) -> Result<()> {
        let mut times = Vec::new();
        for i in 0..30u64 {
            thread::sleep(Duration::from_millis(150 + i * 7 % 17));
            while self.frame()?.is_some() {}
            act(&mut self.tab);
            let color = if i % 2 == 0 {
                [220, 30, 20, 255]
            } else {
                [40, 200, 10, 255]
            };
            times.push(ms(self.until(Self::marker(self.scale, color))?));
        }
        Self::report(name, times);
        Ok(())
    }
}

/// Follow single notches. Each has to pass through other positions on its
/// way, and land exactly where the shell asked.
#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_animates_one_wheel_notch() -> Result<()> {
    let site = Site::new(String::new())?;
    for scale in [1., 1.5] {
        let size = Size::new(900, 600).scaled(scale);
        let mut run = Run {
            tab: Tab::gecko_at(&format!("{}/pace-text", site.origin), size)?,
            scale: f64::from(scale),
        };
        run.tab.title("Ready")?;
        run.until(|f| position(f, f64::from(scale)) == Some(0.))?;
        run.tab.host.send(Input::Motion(600., 300.));
        for (start, step) in [(0., 120.), (120., 120.), (240., -120.), (120., 120.)] {
            run.tab.host.send(Input::Wheel(0., step));
            let begin = Instant::now();
            let mut seen = Vec::new();
            while begin.elapsed() < Duration::from_millis(900) {
                if let Some(y) = run.frame()?.and_then(|f| position(&f, run.scale))
                    && seen.last() != Some(&y)
                {
                    seen.push(y);
                }
                thread::sleep(TICK);
            }
            let end: f64 = start + step;
            ensure!(
                seen.last().is_some_and(|y| (y - end).abs() < 1.),
                "Expected {end} at {scale}x, saw {seen:?}"
            );
            ensure!(seen.len() >= 6, "No animation at {scale}x in {seen:?}");
        }
    }
    Ok(())
}

/// Scroll the leading page, and see what each pane shows until all is quiet.
fn watch(
    group: &mut comparison::Group,
    steps: &[(u64, mellow_host::compare::Action)],
) -> Result<Vec<Vec<f64>>> {
    let mut seen = vec![Vec::new(); group.tabs.len()];
    for &(wait, action) in steps {
        group.step(0.5, 0.65, action)?;
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_millis(wait) {
            group.pump()?;
            for (seen, tab) in seen.iter_mut().zip(&group.tabs) {
                if let Some(y) = tab.host.take_frame().and_then(|f| position(&f, 1.))
                    && seen.last() != Some(&y)
                {
                    seen.push(y);
                }
            }
            thread::sleep(TICK);
        }
    }
    Ok(seen)
}

/// A wheel looks like a wheel in every pane. Each engine animates it, and
/// nothing moves a page while it is under way.
#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn a_wheel_glides_in_every_pane_and_ends_at_the_same_place() -> Result<()> {
    use mellow_host::compare::Action;
    let site = Site::new(String::new())?;
    let notch = Action::Wheel { dx: 0, dy: 120 };
    let engines = comparison::engines();
    for path in ["short-text", "list"] {
        for leader in 0..engines.len() {
            let url = format!("{}/pace-{path}", site.origin);
            let mut group = comparison::Group::new(&url)?.following();
            group.title("Ready")?;
            group.ready()?;
            group.change_leader(leader);
            // The very first notch counts as well, right after the page opened.
            group.step(0.5, 0.65, Action::Motion)?;
            let mut before = 0.;
            for (notches, end) in [(1, 120.), (4, 600.), (1, 720.)] {
                let mut steps = vec![(110, notch); notches];
                steps[notches - 1].0 = 2200;
                let all = watch(&mut group, &steps)?;
                for (engine, seen) in engines.iter().zip(all) {
                    let what = format!(
                        "{engine}, {} leads, {path}: {before} to {end}, saw {seen:?}",
                        engines[leader]
                    );
                    let last = seen.last().with_context(|| what.clone())?;
                    ensure!((last - end).abs() <= 1., "Wrong place. {what}");
                    ensure!(seen.is_sorted(), "Moved back. {what}");
                    // Ladybird shows about ten a second, and fewer on a busy machine.
                    let frames = if *engine == "Ladybird" {
                        1
                    } else {
                        5 * notches
                    };
                    ensure!(seen.len() >= frames, "No animation. {what}");
                }
                before = end;
            }
        }
    }
    Ok(())
}

/// Chromium on Windows has a wheel speed of its own, from the user's settings.
/// Each pane gets the same distance, so it has to move by just that.
#[test]
#[ignore = "Requires the Chromium helper"]
fn a_pane_of_a_comparison_moves_the_distance_it_is_told() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/pace-reach", site.origin);
    let mut data = mellow_host::SiteData::default();
    let host = data.compare("Chromium", url, Size::new(720, 460))?;
    let mut pane = Tab { host, seen: vec![] };
    pane.title("Ready")?;
    thread::sleep(Duration::from_millis(600));
    pane.host.send(Input::Motion(300., 200.));
    pane.host.send(Input::Scroll(0., 120.));
    pane.title("at 0 120")?;
    pane.host.send(Input::Scroll(120., 0.));
    pane.title("at 120 120")?;
    for _ in 0..50 {
        pane.host.send(Input::Scroll(0., 1.));
    }
    pane.title("at 120 170")?;
    pane.host.send(Input::Scroll(40., 80.));
    pane.title("at 160 250")
}

/// The same text takes more room in one engine. The same distance then ends at
/// another place, and the follower gets there in small steps.
#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn a_page_with_another_length_is_lined_up_without_a_jump() -> Result<()> {
    use mellow_host::compare::{Action, Purpose};
    let site = Site::new(String::new())?;
    for leader in 0..2 {
        let url = format!("{}/pace-longer", site.origin);
        let mut group = comparison::Group::pair(&url)?.following();
        group.title("Ready")?;
        group.change_leader(leader);
        group.step(0.5, 0.65, Action::Motion)?;
        let mut steps = vec![(60, Action::Wheel { dx: 0, dy: 120 }); 12];
        steps[11].0 = 2500;
        let all = watch(&mut group, &steps)?;
        let offsets = group.offsets(0.5, 0.65, Purpose::ScrollY)?;
        ensure!(offsets[0].abs_diff(offsets[1]) < 12, "{offsets:?}, {all:?}");
        let other = &all[1 - leader];
        let (lead, follow) = (all[leader].last().unwrap(), other.last().unwrap());
        // It went past its place first, or did not get there by itself.
        ensure!((lead - follow).abs() > 40., "Nothing to line up: {all:?}");
        // Twelve notches took it this far. From there it only comes closer, in
        // more than a few frames.
        let far = 12. * 120.;
        let wheel = other.iter().position(|y| *y == far);
        let rest = &other[wheel.with_context(|| format!("No wheel: {other:?}"))?..];
        let steady = rest.is_sorted() || rest.is_sorted_by(|a, b| a >= b);
        ensure!(steady && rest.len() > 6, "Jumped: {other:?}");
    }
    Ok(())
}

/// The other page looks for what is under the pointer. On a page with
/// thousands of paragraphs that must not hold up what comes after it.
#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_long_page_finds_the_same_place_without_a_pause() -> Result<()> {
    use mellow_host::compare::{Action, Purpose};
    let site = Site::new(String::new())?;
    for leader in [0, 1] {
        let mut pair = comparison::Group::pair(&format!("{}/pace-text", site.origin))?;
        pair.title("Ready")?;
        pair.change_leader(leader);
        pair.rest(1500)?;
        // A paragraph, and a row of a list in which every row is empty.
        for x in [0.5, 0.01] {
            pair.offsets(0.5, 0.65, Purpose::ScrollY)?;
            pair.step(x, 0.65, Action::Motion)?;
            pair.rest(60)?;
            let start = Instant::now();
            pair.offsets(0.5, 0.65, Purpose::ScrollY)?;
            let took = start.elapsed();
            ensure!(
                took < Duration::from_millis(900),
                "Pane {leader} leads at {x}: {took:?}"
            );
        }
    }
    Ok(())
}

/// A script that never yields must not stop a page from scrolling. This
/// also proves that the frames come from Gecko's compositor.
#[test]
#[cfg(not(target_os = "macos"))]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_scrolls_while_a_script_runs() -> Result<()> {
    if env::var("MELLOW_GECKO_SNAPSHOT").as_deref() == Ok("1") {
        return Ok(());
    }
    let site = Site::new(String::new())?;
    let mut run = Run {
        tab: Tab::gecko_at(&format!("{}/pace-stuck", site.origin), Size::new(900, 600))?,
        scale: 1.,
    };
    run.tab.title("Ready")?;
    run.tab.host.send(Input::Motion(600., 300.));
    thread::sleep(Duration::from_millis(1000));
    while run.frame()?.is_some() {}
    let start = Instant::now();
    let mut seen = Vec::new();
    while start.elapsed() < Duration::from_millis(900) {
        run.tab.host.send(Input::Scroll(0., 4.));
        if let Some(y) = run.frame()?.and_then(|frame| position(&frame, 1.))
            && seen.last() != Some(&y)
        {
            seen.push(y);
        }
        thread::sleep(Duration::from_millis(8));
    }
    ensure!(seen.len() >= 10, "The page stood still at {seen:?}");
    Ok(())
}

/// The compositor moves ahead of a busy page. Once it rests, a click has to
/// find the row that is in view.
#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_clicks_what_it_shows_after_a_scroll() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut run = Run {
        tab: Tab::gecko_at(&format!("{}/pace-busy", site.origin), Size::new(900, 600))?,
        scale: 1.,
    };
    run.tab.title("Ready")?;
    run.until(|frame| position(frame, 1.) == Some(0.))?;
    for input in [Input::Scroll(0., 12.), Input::Wheel(0., 120.)] {
        run.tab.host.send(Input::Motion(600., 300.));
        for _ in 0..10 {
            run.tab.host.send(input);
            thread::sleep(Duration::from_millis(20));
        }
        let mut last = None;
        let mut since = Instant::now();
        while since.elapsed() < Duration::from_millis(400) {
            if let Some(y) = run.frame()?.and_then(|frame| position(&frame, 1.))
                && last != Some(y)
            {
                last = Some(y);
                since = Instant::now();
            }
            thread::sleep(TICK);
        }
        let row = (last.unwrap() + 100.) as usize / ROW as usize;
        ensure!(row > 10, "The page did not scroll.");
        run.tab.click_at(12., 100., Button::Left);
        run.tab.title(&format!("row {row}"))?;
    }
    Ok(())
}

/// The helper stops looking at a page that rests. It still has to find
/// movement that nobody announces, and then follow it.
#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_wakes_for_a_worker_after_a_rest() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut run = Run {
        tab: Tab::gecko_at(&format!("{}/pace-worker", site.origin), Size::new(720, 460))?,
        scale: 1.,
    };
    run.tab.title("Ready")?;
    let drawn = |frame: &mellow_host::Frame| at(frame, 50., 50.)[2] == 220;
    let wait = run.until(drawn)?;
    ensure!(wait < Duration::from_secs(9), "Noticed after {wait:?}");
    let start = Instant::now();
    let mut shades = std::collections::BTreeSet::new();
    while start.elapsed() < Duration::from_secs(1) {
        if let Some(frame) = run.frame()? {
            shades.insert(at(&frame, 50., 50.)[1]);
        }
        thread::sleep(TICK);
    }
    ensure!(
        shades.len() > 15,
        "Only {} images in a second",
        shades.len()
    );
    Ok(())
}

fn pace(chromium: bool) -> Result<()> {
    // Leave the benchmark out of an ordinary run of the ignored tests.
    if env::var_os("MELLOW_PACE_CPU").is_none() {
        eprintln!("Run scripts/pace.py for this benchmark.");
        return Ok(());
    }
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let scale = env::var("MELLOW_PACE_SCALE").map_or(Ok(1f64), |v| v.parse())?;
    let size = Size::new(1920, 1080).scaled(scale as f32);
    let mut open = |path: &str| -> Result<Run> {
        let url = format!("{}{path}", site.origin);
        let host = if chromium {
            // The same runtime as the product, with uBlock Origin if it
            // has the patched one.
            let chromium = mellow_host::chromium().context("Chromium is missing.")?;
            profile.open_chromium(&chromium, url, size)?
        } else {
            profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size)?
        };
        Ok(Run {
            tab: Tab {
                host,
                seen: Vec::new(),
            },
            scale,
        })
    };
    println!(
        "PACE {} at {scale}x",
        if chromium { "Chromium" } else { "Gecko" }
    );
    let start = Instant::now();
    let mut text = open("/pace-text")?;
    text.until(Run::marker(scale, [40, 200, 10, 255]))?;
    println!("PACE cold start       {:6.0} ms", ms(start.elapsed()));
    text.tab.title("Ready")?;

    let only = env::var("MELLOW_PACE_ONLY").unwrap_or_default();
    let wants = |part: &str| only.is_empty() || only.split(',').any(|name| name == part);
    let mut burst = Vec::new();
    let mut warm = Vec::new();
    for shade in (40..50).filter(|_| wants("open")) {
        // People read between tabs. Scripts and restored windows do not.
        let calm = shade >= 44;
        if calm {
            thread::sleep(Duration::from_millis(2500));
        }
        let start = Instant::now();
        let mut other = open(&format!("/pace-text?{shade}"))?;
        other.until(Run::marker(scale, [40, 200, shade, 255]))?;
        let times = if calm { &mut warm } else { &mut burst };
        times.push(ms(start.elapsed()));
    }
    Run::report("new tab, burst", burst);
    Run::report("new tab", warm);
    let mut loads = Vec::new();
    for shade in (50..60).filter(|_| wants("open")) {
        let start = Instant::now();
        let url = format!("{}/pace-text?{shade}", site.origin);
        text.tab.host.web(A::Load(url));
        text.until(Run::marker(scale, [40, 200, shade, 255]))?;
        loads.push(ms(start.elapsed()));
        thread::sleep(Duration::from_millis(200));
    }
    Run::report("page load", loads);
    let url = format!("{}/pace-text", site.origin);
    text.tab.host.web(A::Load(url));
    text.until(Run::marker(scale, [40, 200, 10, 255]))?;

    let mut photos = open("/pace-images?90")?;
    photos.until(Run::marker(scale, [40, 200, 90, 255]))?;
    photos.tab.title("Ready")?;
    text.tab.host.freeze(true);
    let mut switches = Vec::new();
    for i in (0..20).filter(|_| wants("switch")) {
        thread::sleep(Duration::from_millis(210));
        let (from, to, shade) = if i % 2 == 0 {
            (&mut photos, &mut text, 10)
        } else {
            (&mut text, &mut photos, 90)
        };
        from.tab.host.freeze(true);
        // The window can show the last image at once. Time the first answer
        // to a click instead, then put the marker back for the next round.
        let start = Instant::now();
        to.tab.host.freeze(false);
        to.tab.click_at(100., 60., Button::Left);
        to.until(Run::marker(scale, [220, 30, 20, 255]))?;
        switches.push(ms(start.elapsed()));
        to.tab.click_at(100., 60., Button::Left);
        to.until(Run::marker(scale, [40, 200, shade, 255]))?;
    }
    Run::report("switch and click", switches);

    if wants("scroll") {
        photos.scroll("images glide", false, Duration::from_micros(8333), 12.)?;
        photos.scroll("images wheel", true, Duration::from_millis(110), 120.)?;
    }
    photos.tab.host.freeze(true);
    text.tab.host.freeze(false);
    if wants("scroll") {
        text.scroll("text glide", false, Duration::from_micros(8333), 12.)?;
        text.scroll("text wheel", true, Duration::from_millis(110), 120.)?;
    }
    if wants("busy") {
        text.tab.host.freeze(true);
        let mut busy = open("/pace-busy?70")?;
        busy.until(Run::marker(scale, [40, 200, 70, 255]))?;
        busy.tab.title("Ready")?;
        busy.scroll("busy glide", false, Duration::from_micros(8333), 12.)?;
        busy.scroll("busy wheel", true, Duration::from_millis(110), 120.)?;
        drop(busy);
        text.tab.host.freeze(false);
    }
    if wants("linked") {
        // A comparison pane lives in the process that serves ordinary tabs.
        // Keep one in view and moving, and watch the tab beside it.
        let engine = if chromium { "Chromium" } else { "Gecko" };
        let url = format!("{}/animation", site.origin);
        let mut pane = profile.compare(engine, url, Size::new(900, 1000))?;
        pane.send(Input::Motion(300., 300.));
        thread::sleep(Duration::from_millis(1500));
        text.scroll("linked glide", false, Duration::from_micros(8333), 12.)?;
        text.scroll("linked wheel", true, Duration::from_millis(110), 120.)?;
        ensure!(pane.take_surface().is_some(), "The pane stopped moving.");
    }
    if wants("answer") {
        text.respond("click", |tab| tab.click_at(100., 60., Button::Left))?;
        text.tab.click_at(100., 150., Button::Left);
        text.respond("type", |tab| tab.type_key(65, 0, "a"))?;
    }
    Ok(())
}

/// What an open browser costs while nobody touches it. One tab is in view.
fn idle(chromium: bool) -> Result<()> {
    if env::var_os("MELLOW_PACE_CPU").is_none() {
        eprintln!("Run scripts/pace.py --idle for this benchmark.");
        return Ok(());
    }
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let tabs: usize = env::var("MELLOW_PACE_TABS").map_or(Ok(1), |v| v.parse())?;
    let caret = env::var("MELLOW_PACE_CARET").as_deref() == Ok("1");
    let mut open = Vec::new();
    for _ in 0..tabs {
        let url = format!("{}/pace-text", site.origin);
        let size = Size::new(1920, 1080);
        let host = if chromium {
            let chromium = mellow_host::chromium().context("Chromium is missing.")?;
            profile.open_chromium(&chromium, url, size)?
        } else {
            profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size)?
        };
        if let Some(Run { tab, .. }) = open.last_mut() {
            tab.host.freeze(true);
        }
        let mut run = Run {
            tab: Tab {
                host,
                seen: Vec::new(),
            },
            scale: 1.,
        };
        run.until(Run::marker(1., [40, 200, 10, 255]))?;
        run.tab.title("Ready")?;
        open.push(run);
    }
    let run = open.last_mut().unwrap();
    run.tab.host.web(A::Focus(true));
    if caret {
        run.tab.click_at(100., 150., Button::Left);
    }
    let start = Instant::now();
    let mut figures = Vec::new();
    for at in [5, 30, 120] {
        while start.elapsed() < Duration::from_secs(at) {
            run.frame()?;
            thread::sleep(Duration::from_millis(20));
        }
        let mut frames = 0;
        let cpu = Cpu::start();
        while start.elapsed() < Duration::from_secs(at + 5) {
            frames += usize::from(run.frame()?.is_some());
            thread::sleep(Duration::from_millis(20));
        }
        figures.push(format!("{at:3} s {:6.1} ms ({frames} frames)", cpu.stop()));
    }
    println!(
        "PACE idle, {tabs} tab{} {} | {} | CPU time per second",
        if tabs == 1 { " " } else { "s" },
        if caret {
            "with a caret"
        } else {
            "at rest     "
        },
        figures.join(" | ")
    );
    Ok(())
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn chromium_idle_cost() -> Result<()> {
    idle(true)
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn gecko_idle_cost() -> Result<()> {
    idle(false)
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn chromium_pace() -> Result<()> {
    pace(true)
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn gecko_pace() -> Result<()> {
    pace(false)
}

/// What one pane showed while the leading one was scrolled.
#[derive(Default)]
struct Track {
    seen: Vec<(Instant, f64)>,
}

impl Track {
    fn watch(&mut self, tab: &Tab) {
        if let Some(y) = tab.host.take_frame().and_then(|frame| position(&frame, 1.))
            && self
                .seen
                .last()
                .is_none_or(|(_, last)| (y - last).abs() > 0.4)
        {
            self.seen.push((Instant::now(), y));
        }
    }

    fn place(&self) -> f64 {
        self.seen.last().map_or(f64::NAN, |(_, y)| *y)
    }
}

/// How a user moves the leading page.
#[derive(Clone, Copy)]
enum Hand {
    /// This many notches, one every 110 ms.
    Wheel(usize),
    /// A second of two fingers on a touchpad, and then the momentum.
    Touchpad,
    /// Page Down, a few times.
    Keys,
}

impl Hand {
    /// When to send what, in milliseconds and pixels.
    fn plan(self) -> Vec<(f64, i16)> {
        match self {
            Self::Wheel(count) => (0..count).map(|i| (110. * i as f64, 120)).collect(),
            Self::Keys => (0..4).map(|i| (450. * i as f64, 0)).collect(),
            Self::Touchpad => {
                let rest = (1..).map(|i| 12. * 0.96f64.powi(i));
                let steps = std::iter::repeat_n(12., 120).chain(rest.take_while(|d| *d >= 1.));
                let mut owed = 0.;
                steps
                    .enumerate()
                    .filter_map(|(i, step)| {
                        owed += step;
                        let whole = f64::floor(owed);
                        owed -= whole;
                        (whole > 0.).then_some((i as f64 * 1000. / 120., whole as i16))
                    })
                    .collect()
            }
        }
    }
}

fn glide(hand: Hand, dy: i16) -> mellow_host::compare::Action {
    use mellow_host::compare::Action;
    match hand {
        Hand::Touchpad => Action::Glide { dx: 0, dy },
        _ => Action::Wheel { dx: 0, dy },
    }
}

/// Every engine follows the one that leads. The frames that count are those
/// with another position in them, from the first movement to the last input.
fn linked(leader: usize) -> Result<()> {
    use mellow_host::compare::Action;
    if env::var_os("MELLOW_PACE_CPU").is_none() {
        eprintln!("Run scripts/pace.py --linked for this benchmark.");
        return Ok(());
    }
    let engines = comparison::engines();
    ensure!(leader < engines.len(), "This engine is missing.");
    let site = Site::new(String::new())?;
    let only = env::var("MELLOW_PACE_ONLY").unwrap_or_default();
    for path in ["short-text", "short-images", "list"] {
        let page = path.trim_start_matches("short-");
        if !only.is_empty() && !only.split(',').any(|name| name == page) {
            continue;
        }
        let mut group =
            comparison::Group::new(&format!("{}/pace-{path}", site.origin))?.following();
        group.title("Ready")?;
        group.ready()?;
        if leader > 0 {
            group.change_leader(leader);
        }
        group.rest(1200)?;
        for (way, hand) in [
            ("first notch", Hand::Wheel(1)),
            ("wheel", Hand::Wheel(30)),
            ("touchpad", Hand::Touchpad),
            ("keys", Hand::Keys),
        ] {
            group.step(0.5, 0.65, Action::Motion)?;
            group.rest(600)?;
            let mut tracks = engines.iter().map(|_| Track::default()).collect::<Vec<_>>();
            let plan = hand.plan();
            let start = Instant::now();
            let mut next = 0;
            let mut last = start;
            while next < plan.len() || last.elapsed() < Duration::from_millis(2500) {
                while let Some((at, dy)) = plan.get(next)
                    && ms(start.elapsed()) >= *at
                {
                    if matches!(hand, Hand::Keys) {
                        group.key(34, "")?;
                    } else {
                        group.step(0.5, 0.65, glide(hand, *dy))?;
                    }
                    last = Instant::now();
                    next += 1;
                }
                group.pump()?;
                for (track, tab) in tracks.iter_mut().zip(&group.tabs) {
                    track.watch(tab);
                }
                thread::sleep(TICK);
            }
            let end = tracks[leader].place();
            for (i, track) in tracks.iter().enumerate() {
                let seen = &track.seen;
                let role = if i == leader { "leads" } else { "follows" };
                let pairs = || seen.windows(2);
                let back = pairs().map(|p| p[0].1 - p[1].1).fold(0., f64::max);
                let until = seen.partition_point(|(when, _)| *when <= last).max(2);
                let moving = &seen[..until.min(seen.len())];
                let span = moving
                    .last()
                    .map_or(f64::NAN, |(when, _)| (*when - moving[0].0).as_secs_f64());
                let mut gaps = moving
                    .windows(2)
                    .map(|p| ms(p[1].0 - p[0].0))
                    .collect::<Vec<_>>();
                let mut steps = pairs().map(|p| p[1].1 - p[0].1).collect::<Vec<_>>();
                let after = |at: Option<&(Instant, f64)>, from: Instant| {
                    at.map_or(f64::NAN, |(when, _)| {
                        when.saturating_duration_since(from).as_secs_f64() * 1000.
                    })
                };
                println!(
                    "PACE {page:<6} {way:<11} {:<8} {role:<7} {:5.1} fps | gap p95 {:5.0} ms | step p95 {:5.1} max {:6.1} px | back {back:5.1} px | starts {:4.0} ms | rests {:5.0} ms after | off {:6.1} px",
                    engines[i],
                    (moving.len().saturating_sub(1)) as f64 / span,
                    percentile(&mut gaps, 95),
                    percentile(&mut steps, 95),
                    percentile(&mut steps, 100),
                    after(seen.first(), start),
                    after(seen.last(), last),
                    track.place() - end,
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn chromium_linked() -> Result<()> {
    linked(0)
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn gecko_linked() -> Result<()> {
    linked(1)
}

#[test]
#[ignore = "a benchmark for scripts/pace.py"]
fn ladybird_linked() -> Result<()> {
    linked(2)
}
