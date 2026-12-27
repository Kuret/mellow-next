//! Local frame delivery check. Read the changing pixels at the host boundary.
//! requestAnimationFrame alone cannot tell whether an image was delivered.
use super::*;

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

#[test]
#[ignore = "requires a Wayland display and the Chromium helper"]
fn browser_animation() -> Result<()> {
    ensure!(
        env::var_os("WAYLAND_DISPLAY").is_some(),
        "This test needs a Wayland display"
    );
    let site = Site::new(String::new())?;
    let mut profile = mellow_host::SiteData::default();
    let mut size = Size::new(1280, 720);
    let mut host = profile.chromium(
        env::var("MELLOW_CEF_OSR")?.into(),
        format!("{}/animation", site.origin),
        size,
        true,
    )?;
    ensure!(
        host.can_inspect(),
        "Wayland unavailable, started a headless helper"
    );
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
            if let Ok(expected) = env::var("MELLOW_RENDERER_MATCH") {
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
        let start = Instant::now();
        let mut distinct = Vec::new();
        let mut last = None;
        let mut count = 0;
        while start.elapsed() < Duration::from_secs(3) {
            if let Some(reason) = host.error() {
                bail!("{reason}")
            }
            if let Some(f) = host.take_frame() {
                count += 1;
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
                        "Unexpected color along the far edge"
                    );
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
        let mut gaps = distinct.windows(2).map(|p| p[1] - p[0]).collect::<Vec<_>>();
        gaps.sort_unstable();
        let (w, h) = size.pixels().pair();
        let elapsed = (*distinct.last().unwrap() - distinct[0]).as_secs_f64();
        eprintln!(
            "{w}x{h} @ {scale}x | {} distinct frames | {:.1} fps | p95 gap {:.1?}",
            distinct.len(),
            gaps.len() as f64 / elapsed,
            gaps[95 * gaps.len() / 100]
        );
    }
    Ok(())
}
