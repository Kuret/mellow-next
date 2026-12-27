//! Opt-in, process-wide imports to GPUI's image atlas. These timestamps
//! describe texture availability, not monitor presentation or JS callbacks.
use gpui_renderer_wgpu::wgpu::Texture;
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const WINDOW: usize = 120;

#[derive(Default)]
struct Trace {
    previous: Option<Instant>,
    size: (u32, u32),
    fallback: bool,
    count: u64,
    intervals: Vec<Duration>,
}

pub(super) fn record(texture: &Texture, fallback: Option<anyhow::Error>) {
    static TRACE: OnceLock<Option<Mutex<Trace>>> = OnceLock::new();
    if let Some(state) = TRACE.get_or_init(|| {
        (std::env::var("MELLOW_GRAPHICS_TRACE").as_deref() == Ok("1")).then(Mutex::default)
    }) && let Ok(mut trace) = state.lock()
    {
        trace.record(
            Instant::now(),
            (texture.width(), texture.height()),
            fallback,
        );
    }
}

impl Trace {
    fn record(&mut self, now: Instant, size: (u32, u32), fallback: Option<anyhow::Error>) {
        self.count += 1;
        let mode = if fallback.is_some() {
            "Readback"
        } else {
            "Vulkan"
        };
        let (w, h) = size;
        let gap = self
            .previous
            .replace(now)
            .map(|then| now.duration_since(then));
        if self.size != size
            || self.fallback != fallback.is_some()
            || gap.is_none_or(|v| v >= Duration::from_secs(1))
        {
            self.size = size;
            self.fallback = fallback.is_some();
            self.intervals.clear();
            eprintln!("{mode} texture {} {w}x{h}", self.count);
            if let Some(error) = fallback {
                eprintln!("Chromium readback. {error}");
            }
            return;
        }
        if let Some(delta) = gap {
            self.intervals.push(delta);
        }
        if self.intervals.len() == WINDOW {
            self.intervals.sort_unstable();
            let elapsed = self.intervals.iter().sum::<Duration>().as_secs_f64();
            let hz = WINDOW as f64 / elapsed;
            let p95 = self.intervals[WINDOW * 95 / 100 - 1].as_secs_f64() * 1000.0;
            let worst = self.intervals[WINDOW - 1].as_secs_f64() * 1000.0;
            eprintln!(
                "{mode} imports {} {w}x{h} {hz:.1}/s p95 {p95:.1}ms max {worst:.1}ms",
                self.count
            );
            self.intervals.clear();
        }
    }
}
