//! Check actual decoded frames, including a change after an initial still.
//! The fixture has no sound. The first 18 frames have the same luminance.
//! Regenerate with
//! ffmpeg -v error -nostdin -f lavfi -i "color=c=gray:s=64x48:r=12:d=9,geq=lum='if(lt(N,18),64,40+mod((N-18)*17,170))':cb=128:cr=128" -an -filter_threads 1 -c:v libvpx -threads 1 -crf 5 -g 12 -flags +bitexact -fflags +bitexact -map_metadata -1 -f webm luma.webm
use super::*;

pub(super) const PAGE: &str = r#"<!doctype html>
<style>*{margin:0}video{display:block;width:100vw;height:100vh;object-fit:fill}</style>
<video id="movie" autoplay muted playsinline src="/luma.webm"></video>
<script>
movie.onplaying=()=>document.title="Playing";
movie.onerror=()=>document.title="Video error";
movie.onclick=event=>{event.preventDefault(); movie.requestFullscreen();};
document.onfullscreenchange=()=>movie.play();
</script>"#;

#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_playback() -> Result<()> {
    playback(|p, url, size| p.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_playback() -> Result<()> {
    playback(|p, url, size| p.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true))
}

pub(super) fn embed(origin: &str) -> Vec<u8> {
    format!(r#"<!doctype html><title>Player</title>
<style>body{{margin:0;background:#1470d0}}iframe{{display:block;width:60vw;height:60vh;border:none}}</style>
<iframe allowfullscreen allow="fullscreen; autoplay" src="{origin}/movie"></iframe>
<script>
document.onfullscreenchange=()=>document.title=document.fullscreenElement?'Full screen':'Windowed';
</script>"#).into_bytes()
}

#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_embedded_playback() -> Result<()> {
    embedded_playback(|p, url, size| p.gecko(env::var("MELLOW_GECKO")?.into(), url, size))
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_embedded_playback() -> Result<()> {
    embedded_playback(|p, url, size| {
        p.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true)
    })
}

pub(super) fn embedded_playback(
    open: impl FnOnce(&mut mellow_host::SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let player = Site::new(String::new())?;
    let site = Site::new(player.origin.clone())?;
    let address = format!("{}/movie", site.origin);
    let mut profile = mellow_host::SiteData::default();
    let size = Size::new(720, 460);
    let mut tab = Tab {
        host: open(&mut profile, address.clone(), size)?,
        seen: Vec::new(),
    };
    tab.address(&address, true)?;
    let normal = |f: &mellow_host::Frame| {
        size.accepts(f.size)
            && luma(f, 0.3).is_some()
            && f.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff])
    };
    tab.paint(normal)?;
    tab.click_at(120., 96., Button::Left);
    tab.wait(|e| matches!(e, E::Fullscreen(true)))?;
    tab.title("Full screen")?;
    let screen = Size::new(914, 517).scaled(1.25);
    tab.host.send(Input::Resize(screen));
    // A changed center pixel alone can still be inside the original frame.
    // Sample below the embedded player and check real video keeps moving.
    let sample = |f: &mellow_host::Frame| screen.accepts(f.size).then(|| luma(f, 0.8)).flatten();
    let mut previous = None::<u8>;
    for _ in 0..5 {
        let f = tab
            .paint(|f| sample(f).is_some_and(|v| previous.is_none_or(|old| v.abs_diff(old) > 8)))?;
        previous = sample(&f);
    }
    tab.host.web(A::ExitFullscreen);
    tab.wait(|e| matches!(e, E::Fullscreen(false)))?;
    tab.title("Windowed")?;
    tab.host.send(Input::Resize(size));
    tab.paint(normal)?;
    Ok(())
}

fn luma(f: &mellow_host::Frame, y: f64) -> Option<u8> {
    let row = (f64::from(f.size.height()) * y) as usize;
    let i = (row * f.size.width() as usize + f.size.width() as usize / 2) * 4;
    let [b, g, r, a] = f.pixels[i..i + 4].try_into().unwrap();
    (a == 255 && b.abs_diff(g) < 4 && g.abs_diff(r) < 4 && (12..=229).contains(&g)).then_some(g)
}

pub(super) fn playback(
    open: impl FnOnce(&mut mellow_host::SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/movie", site.origin);
    let mut profile = mellow_host::SiteData::default();
    let size = Size::new(720, 460);
    let host = open(&mut profile, url, size)?;
    let mut tab = Tab {
        host,
        seen: Vec::new(),
    };
    tab.title("Playing")?;
    let grey = |f: &mellow_host::Frame| luma(f, 0.5);
    tab.paint(|f| grey(f).is_some())?;
    tab.click(45.);
    tab.wait(|e| matches!(e, E::Fullscreen(true)))?;
    let screen = Size::new(914, 517).scaled(1.25);
    tab.host.send(Input::Resize(screen));
    let start = Instant::now();
    let mut last = None::<u8>;
    let mut changes = 0;
    while start.elapsed() < Duration::from_secs(4) {
        if let Some(reason) = tab.host.error() {
            bail!("{reason}")
        };
        if let Some(frame) = tab.host.take_frame()
            && screen.accepts(frame.size)
            && let Some(luma) = grey(&frame)
            && last.is_none_or(|v| v.abs_diff(luma) > 8)
        {
            last = Some(luma);
            changes += 1;
        }
        thread::sleep(Duration::from_millis(6));
    }
    eprintln!("{changes} distinct video frames during fullscreen playback");
    ensure!(changes >= 14, "Video stalled after its first still frame");
    tab.host.web(A::ExitFullscreen);
    tab.wait(|e| matches!(e, E::Fullscreen(false)))?;
    tab.host.send(Input::Resize(size));
    tab.paint(|f| size.accepts(f.size) && grey(f).is_some())?;
    Ok(())
}
