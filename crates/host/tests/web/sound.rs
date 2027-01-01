//! Measure the two actual signals, rather than a reported mute flag.
//! Run only under scripts/test-audio.sh, with no machine audio devices.
use super::*;
use mellow_host::SiteData;
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    sync::mpsc,
};

pub(super) const PAGE: &str = r#"<!doctype html>
<title>Audio case ready</title>
<style>body {margin:0;background:#1470d0} video {display:block;width:100vw;height:60vh}</style>
<button style="display:block;border:0;background:none;width:100%;height:90px">Play</button>
<video id="film" loop playsinline></video>
<script>
film.onplaying=()=>document.title="Audio case playing";
film.onerror=()=>document.title="Video error";
film.src = location.pathname + ".webm";
let clicks=0;
document.querySelector("button").onclick=async()=>{
  try {
    if (++clicks===1) return await film.play();
    if (clicks===2) {
      document.title="Audio case renamed";
      return;
    }
    film.pause();
    const context = window.audio = new AudioContext();
    const wave = context.createOscillator(), gain = context.createGain();
    wave.frequency.value = 750;
    gain.gain.value = 0.1;
    wave.connect(gain).connect(context.destination);
    wave.start();
    await context.resume();
    document.title="Audio case oscillator";
  } catch(e) { document.title=e.name; }
};
</script>"#;

struct Monitor {
    child: Child,
    levels: mpsc::Receiver<(Instant, [u32; 2])>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Monitor {
    fn start() -> Result<Self> {
        ensure!(env::var("MELLOW_NULL_SINK")? == "check");
        ensure!(env::var("XDG_RUNTIME_DIR")? == "/run/sound");
        ensure!(!std::path::Path::new("/dev/snd").exists());
        let mut child = Command::new("parec")
            .args([
                "--server=unix:/run/sound/pulse/native",
                "--device=check.monitor",
                "--format=s16le",
                "--rate=48000",
                "--channels=1",
                "--latency-msec=20",
            ])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut reader = child.stdout.take().unwrap();
        let (send, levels) = mpsc::channel();
        thread::spawn(move || {
            // 20 ms of mono PCM. Both test frequencies have an integer
            // number of cycles in this interval.
            let mut pcm = [0; 1920];
            while reader.read_exact(&mut pcm).is_ok() {
                let tones = [750.0, 1250.0].map(|hz| {
                    let mut a = 0.0;
                    let mut b = 0.0;
                    let step = hz * std::f64::consts::TAU / 48_000.0;
                    for (n, frame) in pcm.as_chunks::<2>().0.iter().enumerate() {
                        let sample = i16::from_le_bytes(*frame) as f64;
                        let (s, c) = (n as f64 * step).sin_cos();
                        a += sample * s;
                        b += sample * c;
                    }
                    (a.hypot(b) / 480.0) as u32
                });
                if send.send((Instant::now(), tones)).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, levels })
    }

    fn expect(&self, step: &str, required: [bool; 2]) -> Result<()> {
        let start = Instant::now();
        let mut samples = 0;
        let mut last = [0, 0];
        while start.elapsed() < Duration::from_secs(5) {
            let (at, levels) = self.levels.recv_timeout(Duration::from_secs(2))?;
            if at < start {
                continue;
            }
            last = levels;
            if (0..2).all(|i| {
                if required[i] {
                    levels[i] > 300
                } else {
                    levels[i] < 60
                }
            }) {
                samples += 1;
                if samples == 12 {
                    println!("{step} {levels:?}");
                    return Ok(());
                }
            } else {
                samples = 0;
            }
        }
        bail!("{step} expected {required:?} but measured {last:?}")
    }
}

fn check_labels(application: &str) -> Result<()> {
    let list = Command::new("pactl")
        .args(["--format=json", "list", "sink-inputs"])
        .output()?;
    ensure!(list.status.success());
    let streams: Vec<serde_json::Value> = serde_json::from_slice(&list.stdout)?;
    ensure!(!streams.is_empty());
    for stream in streams {
        let properties = &stream["properties"];
        let labels = properties.to_string();
        ensure!(
            !labels.contains("Audio case")
                && !labels.contains("tone-")
                && !labels.contains("127.0.0.1"),
            "A page title or URL reached the mixer"
        );
        ensure!(
            properties["application.name"] == application,
            "Unexpected application name {}",
            properties["application.name"]
        );
    }
    Ok(())
}

fn play(
    application: &str,
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    for profile in [SiteData::default(), SiteData::restricted(None)] {
        playback(application, profile, &launch)?;
    }
    Ok(())
}

fn playback(
    application: &str,
    mut profile: SiteData,
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let sink = Monitor::start()?;
    let site = Site::new(String::new())?;
    let mut open = |page: &str| -> Result<Tab> {
        let host = launch(
            &mut profile,
            format!("{}/tone-{page}", site.origin),
            Size::new(720, 460),
        )?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Audio case ready")?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        tab.click(45.);
        tab.title("Audio case playing")?;
        Ok(tab)
    };
    let mut a = open("a")?;
    sink.expect("first page", [true, false])?;
    let b = open("b")?;
    sink.expect("two pages", [true, true])?;
    check_labels(application)?;
    a.click(45.);
    a.title("Audio case renamed")?;
    sink.expect("rename", [true, true])?;
    check_labels(application)?;
    a.host.web(A::Mute(true));
    sink.expect("mute first", [false, true])?;
    b.host.freeze(true);
    sink.expect("hide second", [false, false])?;
    a.host.freeze(true);
    a.host.freeze(false);
    sink.expect("show muted first", [false, false])?;
    a.host.web(A::Mute(false));
    sink.expect("unmute first", [true, false])?;
    b.host.freeze(false);
    sink.expect("restore second", [true, true])?;
    a.click(45.);
    a.title("Audio case oscillator")?;
    sink.expect("Web Audio", [true, true])?;
    check_labels(application)?;
    a.host.web(A::Mute(true));
    sink.expect("mute Web Audio", [false, true])?;
    a.host.web(A::Mute(false));
    sink.expect("unmute Web Audio", [true, true])?;
    a.host.stop();
    sink.expect("close first", [false, true])?;
    let _retired = profile.retire();
    sink.expect("lock", [false, false])
}

#[test]
#[ignore = "scripts/test-audio.sh"]
fn chromium_stock() -> Result<()> {
    play("Mellow Next", |profile, url, size| {
        profile.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true)
    })
}
#[test]
#[ignore = "scripts/test-audio.sh"]
fn chromium_with_ublock() -> Result<()> {
    let binary = env::var("MELLOW_CEF_UBO")?;
    playback("Mellow Next", SiteData::default(), |profile, url, size| {
        profile.chromium_ubo(binary.clone().into(), url, size)
    })
}
#[test]
#[ignore = "scripts/test-audio.sh"]
fn gecko() -> Result<()> {
    play("Mellow Next", |profile, url, size| {
        profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size)
    })
}
#[test]
#[ignore = "scripts/test-audio.sh"]
fn webkit() -> Result<()> {
    play("Mellow Next", |profile, url, size| {
        profile.webkit(env::var("MELLOW_WEBKIT")?.into(), url, size, true)
    })
}
#[cfg(feature = "ladybird-profiles")]
#[test]
#[ignore = "scripts/test-audio.sh"]
fn ladybird() -> Result<()> {
    play("Ladybird", |profile, url, size| {
        profile.ladybird_probe(env::var("MELLOW_LADYBIRD")?.into(), url, size)
    })
}
