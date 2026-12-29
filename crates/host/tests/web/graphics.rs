//! Local frame delivery check. Read the changing pixels at the host boundary.
//! requestAnimationFrame alone cannot tell whether an image was delivered.
use super::*;
#[cfg(target_os = "linux")]
use anyhow::Context;

#[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
#[path = "process_cost.rs"]
mod process_cost;

pub(super) const ANIMATION: &[u8] = br#"<!doctype html>
<style>*{margin:0}canvas{display:block;width:100vw;height:100vh}</style>
<canvas id=surface></canvas>
<script>
  const gl=surface.getContext('webgl2',{antialias:false, alpha:false});
  const ctx=gl ? null : surface.getContext('2d',{alpha:false});
  const info=gl?.getExtension('WEBGL_debug_renderer_info');
  document.title=gl ? 'WebGL2 '+(info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : 'unknown') : 'Canvas2D';
  function resize() {
    surface.width=Math.round(innerWidth*devicePixelRatio);
    surface.height=Math.round(innerHeight*devicePixelRatio);
  }
  resize();
  addEventListener('resize',resize);
  let frame=0;
  function paint() {
    frame=(frame+1)%256;
    if(gl) {
      gl.clearColor(0.25,frame/255,0.75,1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    } else {
      ctx.fillStyle='rgb(64,'+frame+',191)';
      ctx.fillRect(0,0,surface.width,surface.height);
    }
    requestAnimationFrame(paint);
  }
  requestAnimationFrame(paint);
</script>"#;

// On Windows, the child re-enters this binary through gecko_animation.
// install() exits before the child can open a page or start a second probe.
fn install_probe() {
    #[cfg(windows)]
    mellow_host::texture_probe::install(&["--ignored", "--exact", "graphics::gecko_animation"]);
}

#[test]
#[ignore = "requires a Windows or Wayland display with the Chromium helper"]
fn browser_animation() -> Result<()> {
    install_probe();
    #[cfg(target_os = "linux")]
    ensure!(
        env::var_os("WAYLAND_DISPLAY").is_some(),
        "This test needs a Wayland display"
    );
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let size = Size::new(1280, 720);
    let launch = Instant::now();
    let host = profile.chromium(
        env::var("MELLOW_CEF_OSR")?.into(),
        format!("{}/animation", site.origin),
        size,
        true,
    )?;
    ensure!(host.can_inspect(), "The helper started without a display.");
    measure_animation(host, size, true, launch)
}

#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_animation() -> Result<()> {
    install_probe();
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let size = Size::new(1280, 720);
    let launch = Instant::now();
    let host = profile.gecko(
        env::var("MELLOW_GECKO")?.into(),
        format!("{}/animation", site.origin),
        size,
    )?;
    measure_animation(host, size, false, launch)
}

#[test]
#[ignore = "requires the Chromium helper"]
fn chromium_restricted_frames() -> Result<()> {
    restricted_frames(true)
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_restricted_frames() -> Result<()> {
    restricted_frames(false)
}

fn restricted_frames(chromium: bool) -> Result<()> {
    install_probe();
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::restricted(None);
    let url = format!("{}/animation", site.origin);
    let size = Size::new(519, 335);
    let host = if chromium {
        profile.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true)?
    } else {
        profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size)?
    };
    ensure!(
        !host.can_inspect(),
        "Inspection enabled for a restricted page"
    );
    let start = Instant::now();
    loop {
        if let Some(reason) = host.error() {
            bail!("{reason}");
        }
        if let Some(surface) = host.take_surface() {
            let mellow_host::Surface::Pixels(frame) = surface else {
                bail!("Unexpected hardware frame in a restricted profile");
            };
            if frame.pixels[0].abs_diff(191) <= 1 && frame.pixels[2].abs_diff(64) <= 1 {
                return Ok(());
            }
        }
        ensure!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
#[test]
#[ignore = "Requires the offline Ladybird profile helper"]
fn ladybird_animation() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let size = Size::new(1280, 720);
    let start = Instant::now();
    let host = profile.ladybird_probe(
        env::var("MELLOW_LADYBIRD")?.into(),
        format!("{}/animation", site.origin),
        size,
    )?;
    measure_animation(host, size, false, start)
}

#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_canvas_scale_changes() -> Result<()> {
    install_probe();
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let base = Size::new(1280, 720);
    let url = format!("{}/animation", site.origin);
    let host = profile.gecko(env::var("MELLOW_GECKO")?.into(), url, base)?;
    scale_changes(
        Tab {
            host,
            seen: Vec::new(),
        },
        base,
    )
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_disposable_canvas_scale_changes() -> Result<()> {
    let site = Site::new(String::new())?;
    let base = Size::new(1280, 720);
    scale_changes(
        Tab::gecko_at(&format!("{}/animation", site.origin), base)?,
        base,
    )
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_static_scale_burst() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let base = Size::new(720, 460);
    let mut tab = Tab {
        host: profile.gecko(
            env::var("MELLOW_GECKO")?.into(),
            format!("{}/screen", site.origin),
            base,
        )?,
        seen: Vec::new(),
    };
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for (width, height, scale) in [
        (810, 500, 1.5),
        (720, 460, 2.),
        (721, 461, 1.25),
        (720, 460, 1.),
    ] {
        for step in 0..24 {
            let temporary = Size::new(750 + step, 480).scaled(if step % 2 == 0 { 1.5 } else { 1. });
            tab.host.send(Input::Resize(temporary));
        }
        let size = Size::new(width, height).scaled(scale);
        tab.host.send(Input::Resize(size));
        tab.paint(|f| size.accepts(f.size) && f.pixels.ends_with(&[0xd0, 0x70, 0x14, 0xff]))?;
        tab.click(128.);
        tab.title(&format!("click {scale} {width} {height}"))?;
    }
    Ok(())
}

fn scale_changes(mut tab: Tab, base: Size) -> Result<()> {
    tab.wait(
        |e| matches!(e,E::Title {title,..} if title.starts_with("WebGL2 ") || title=="Canvas2D"),
    )?;
    let cycles = env::var("MELLOW_TEST_SCALE_CYCLES")
        .unwrap_or_else(|_| "4".into())
        .parse::<usize>()?;
    ensure!((1..=128).contains(&cycles));
    let mut failed = 0;
    for round in 0..cycles {
        for scale in [1.5, 2., 1.5, 1.] {
            let size = base.scaled(scale);
            tab.host.send(Input::Resize(size));
            let started = Instant::now();
            let frame = tab.paint(|f| {
                size.accepts(f.size)
                    && f.pixels[0].abs_diff(191) <= 1
                    && f.pixels[2].abs_diff(64) <= 1
            })?;
            // A correctly sized frame can still hold a stale, smaller
            // layout. Check the first canvas we would show to the user.
            let stride = frame.size.width() as usize * 4;
            let sample = &frame.pixels[..4];
            let width = frame.pixels[..stride]
                .as_chunks::<4>()
                .0
                .iter()
                .take_while(|px| *px == sample)
                .count();
            let height = frame
                .pixels
                .chunks_exact(stride)
                .take_while(|row| row.starts_with(sample))
                .count();
            if width * 4 != stride
                || height * stride != frame.pixels.len()
                || !frame.pixels.ends_with(sample)
            {
                failed += 1;
                eprintln!(
                    "Round {round} at {scale}x after {:?}, canvas {width}x{height}, frame {}x{}",
                    started.elapsed(),
                    frame.size.width(),
                    frame.size.height()
                );
            }
        }
    }
    ensure!(
        failed == 0,
        "Incomplete canvas on {failed} of {} frames",
        cycles * 4
    );
    Ok(())
}

fn measure_animation(
    mut host: Box<dyn Host>,
    mut size: Size,
    chromium: bool,
    launch: Instant,
) -> Result<()> {
    let start = Instant::now();
    loop {
        if let Some(reason) = host.error() {
            bail!("{reason}");
        }
        let renderer = host.events().into_iter().find_map(|e| match e {
            E::Title { title, .. } if title.starts_with("WebGL2 ") || title == "Canvas2D" => {
                Some(title)
            }
            _ => None,
        });
        if let Some(name) = renderer {
            eprintln!("Animation renderer {name}");
            if (chromium || env::var_os("MELLOW_LADYBIRD").is_some())
                && let Ok(expected) = env::var("MELLOW_RENDERER_MATCH")
            {
                ensure!(
                    name.starts_with("WebGL2 ") && !expected.is_empty() && name.contains(&expected),
                    "Unexpected renderer {name}"
                );
            }
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "No renderer title"
        );
        thread::sleep(Duration::from_millis(5));
    }
    for scale in [1.0, 1.5, 2.0] {
        size = size.scaled(scale);
        host.send(Input::Resize(size));
        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
        let before = env::var_os("MELLOW_LADYBIRD")
            .map(|_| process_cost::Processes::snapshot())
            .transpose()?;
        let start = Instant::now();
        let mut distinct = Vec::new();
        let mut last = None;
        let mut count = 0;
        let mut textures = 0;
        #[cfg(target_os = "linux")]
        let mut held = None;
        while start.elapsed() < Duration::from_secs(3) {
            if let Some(reason) = host.error() {
                bail!("{reason}")
            }
            if let Some(surface) = host.take_surface() {
                count += 1;
                if matches!(surface, mellow_host::Surface::Texture(_)) {
                    textures += 1;
                }
                let f = match surface {
                    #[cfg(target_os = "linux")]
                    mellow_host::Surface::Texture(texture) => {
                        let frame = texture.readback()?;
                        if held.is_none()
                            && size.accepts(frame.size)
                            && frame.pixels[0].abs_diff(191) <= 1
                            && frame.pixels[2].abs_diff(64) <= 1
                        {
                            held = Some((texture, frame.pixels.clone()));
                        }
                        frame
                    }
                    other => other.into_frame()?,
                };
                let sample = &f.pixels[..4];
                if !size.accepts(f.size) {
                    continue;
                }
                if sample[0].abs_diff(191) <= 1
                    && sample[2].abs_diff(64) <= 1
                    && sample[3] == 255
                    && Some(sample[1]) != last
                {
                    ensure!(
                        f.pixels.ends_with(sample),
                        "Unexpected far edge at {scale}x after {:?} on frame {count} ({:?}). Top left {sample:?}, top right {:?}, bottom left {:?}, bottom right {:?}",
                        start.elapsed(),
                        f.size,
                        &f.pixels[f.size.width() as usize * 4 - 4..f.size.width() as usize * 4],
                        &f.pixels[f.pixels.len() - f.size.width() as usize * 4..][..4],
                        &f.pixels[f.pixels.len() - 4..]
                    );
                    if distinct.is_empty() && scale == 1. {
                        eprintln!("First complete animation frame in {:.1?}", launch.elapsed());
                    }
                    distinct.push(start.elapsed());
                    last = Some(sample[1]);
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        ensure!(
            distinct.len() >= 10,
            "Too few distinct frames at {scale}x, {} of {count}",
            distinct.len()
        );
        let shared = env::var("MELLOW_ACCELERATED").as_deref() == Ok("shared");
        let require_textures = if chromium {
            shared
        } else if cfg!(all(target_os = "linux", feature = "ladybird-profiles"))
            && env::var_os("MELLOW_LADYBIRD").is_some()
        {
            let required = env::var("MELLOW_LADYBIRD_TEXTURES").as_deref() == Ok("1")
                && env::var_os("MELLOW_TEST_RENDER_NODE").is_some();
            ensure!(required || textures == 0, "Unexpected texture at {scale}x");
            required
        } else if cfg!(target_os = "linux") {
            shared && env::var_os("MELLOW_GECKO_RENDER_NODE").is_some()
        } else {
            cfg!(windows)
                && env::var("MELLOW_GECKO_COMPOSITOR").as_deref() == Ok("1")
                && (shared || env::var("MELLOW_GECKO_D3D11").as_deref() == Ok("1"))
        };
        #[cfg(windows)]
        let require_textures = if env::var("MELLOW_TEST_EXPECT_PIXELS").as_deref() == Ok("1") {
            ensure!(require_textures, "Texture sharing was never requested");
            ensure!(textures == 0, "Unexpected shared texture at {scale}x");
            false
        } else {
            require_textures
        };
        if require_textures {
            ensure!(textures >= 10, "No hardware buffers at {scale}x");
            #[cfg(target_os = "linux")]
            {
                // A renderer often recycles two or three buffers. The shell
                // can retain an earlier image across hundreds of repaints.
                let (texture, pixels) = held.context("No complete hardware frame")?;
                ensure!(
                    texture.readback()?.pixels == pixels,
                    "The helper reused a visible texture at {scale}x"
                );
            }
        }
        let mut gaps = distinct.windows(2).map(|p| p[1] - p[0]).collect::<Vec<_>>();
        gaps.sort_unstable();
        let (w, h) = size.pixels().pair();
        let elapsed = (*distinct.last().unwrap() - distinct[0]).as_secs_f64();
        eprintln!(
            "{w}x{h} @ {scale}x | {textures} textures | {} distinct frames | {:.1} fps | p95 gap {:.1?}",
            distinct.len(),
            gaps.len() as f64 / elapsed,
            gaps[95 * gaps.len() / 100]
        );
        #[cfg(all(target_os = "linux", feature = "ladybird-profiles"))]
        if let Some(before) = before {
            before.report(distinct.len())?;
        }
    }
    Ok(())
}
#[test]
#[ignore = "requires a separate Windows or Wayland display with the Chromium helper"]
fn browser_animation_sibling() -> Result<()> {
    animation_sibling(true)
}

#[test]
#[ignore = "requires a Gecko build with the Mellow chrome module"]
fn gecko_animation_sibling() -> Result<()> {
    animation_sibling(false)
}

fn animation_sibling(chromium: bool) -> Result<()> {
    install_probe();
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let mut open = |path: &str, size: Size| -> Result<Tab> {
        let url = format!("{}/{}", site.origin, path);
        let host = if chromium {
            profile.chromium(env::var("MELLOW_CEF_OSR")?.into(), url, size, true)?
        } else {
            profile.gecko(env::var("MELLOW_GECKO")?.into(), url, size)?
        };
        Ok(Tab {
            host,
            seen: Vec::new(),
        })
    };
    let mut animated = open("animation", Size::new(519, 335))?;
    animated.wait(|event| {
        matches!(event, E::Title { title, .. } if title.starts_with("WebGL2 ") || title == "Canvas2D")
    })?;
    animated.paint(|f| f.pixels[0] == 191)?;
    let mut still = open("select", Size::new(721, 461).scaled(1.25))?;
    still.title("Pick")?;
    let blue = [208, 112, 20, 255];
    for scale in [1.25, 1.0, 1.5, 2.0] {
        let size = Size::new(721, 461).scaled(scale);
        still.host.send(Input::Resize(size));
        let painted = |frame: &mellow_host::Frame, x: f32| {
            let at =
                ((frame.size.width() * (106. * scale) as u32 + (x * scale) as u32) * 4) as usize;
            frame.pixels[at..at + 4] != blue
        };
        let plain = |f: &mellow_host::Frame| {
            size.accepts(f.size) && f.pixels.ends_with(&blue) && !painted(f, 40.)
        };
        still.paint(plain)?;
        still.click(18.);
        let overlay = still.paint(|f| size.accepts(f.size) && painted(f, 40.))?;
        if !chromium {
            // The field is 224 CSS pixels wide on every monitor. Include
            // room for the shadow, but catch a second application of DPI.
            ensure!(
                painted(&overlay, 190.) && !painted(&overlay, 265.),
                "Incorrect popup scale at {scale}x"
            );
        }
        animated.paint(|f| f.pixels[0] == 191)?;
        still.click(106.);
        if !chromium && scale == 1.25 {
            still.title("Chosen Guillemot")?;
        }
        still.paint(plain)?;
    }
    // A close racing an in-flight image must release that exact image.
    drop(animated);
    still.host.send(Input::Resize(Size::new(733, 459)));
    still.painted(blue)?;
    let mut later = open("picker", Size::new(624, 328))?;
    later.title("Target visible")?;
    later.painted(blue)?;
    Ok(())
}
