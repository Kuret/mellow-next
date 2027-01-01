//! A closed set of gestures for the compiled trail guide only. This never
//! generates platform input, reads a normal page or takes a script argument.
use super::{Comparison, Pane};
use crate::layout::Pos;
use anyhow::{Context as _, Result, bail, ensure};
use gpui::{point, px};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Report {
    clicks: u16,
    wheels: u16,
    selected: u16,
    hover: u16,
    progress: u16,
    width: u16,
    height: u16,
    controls: [(u16, u16); 3],
}

impl Report {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut fields = text.strip_prefix("Guide ")?.split(' ');
        let mut n = || fields.next()?.parse::<u16>().ok();
        let data = Self {
            clicks: n()?,
            selected: n()?,
            hover: n()?,
            progress: n()?,
            width: n()?,
            height: n()?,
            controls: [(n()?, n()?), (n()?, n()?), (n()?, n()?)],
            wheels: n()?,
        };
        (fields.next().is_none()
            && data.selected <= 1
            && data.hover <= 2
            && data.progress <= 1000
            && data
                .controls
                .iter()
                .all(|&(x, y)| x > 0 && y > 0 && x < data.width && y < data.height))
        .then_some(data)
    }

    fn current(pane: &Pane) -> Option<Self> {
        let data = pane.guide?;
        let (w, h) = pane.css_viewport()?;
        // Engines round CSS pixels differently on fractional scales.
        (w.abs_diff(data.width) <= 1 && h.abs_diff(data.height) <= 1).then_some(data)
    }

    fn at(self, pane: &Pane, index: usize) -> Pos {
        let (x, y) = self.controls[index];
        let offset = |xy: u16, extent: u16, length| {
            px(f32::from(xy) / f32::from(extent) * f32::from(length))
        };
        pane.bounds.origin
            + point(
                offset(x, self.width, pane.bounds.size.width),
                offset(y, self.height, pane.bounds.size.height),
            )
    }

    fn clicked(self, expected: u16) -> bool {
        self.clicks == expected && self.selected == expected % 2
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Load,
    Capture,
    Return,
    HoverAfterCapture,
    Hover,
    Click,
    Down,
    Up,
}

fn marked_frame(frame: mellow_host::compare::Pixels<'_>) -> bool {
    if frame.width < 12 || frame.height < 12 {
        return false;
    }
    let sample = |y: u32, color: [u8; 4]| {
        let start = (y as usize * frame.width as usize + 4) * 4;
        frame.bgra.get(start..start + 4).is_some_and(|pixel| {
            pixel
                .iter()
                .zip(color)
                .all(|(&actual, expected)| actual.abs_diff(expected) <= 5)
        })
    };
    sample(4, [0xd0, 0x70, 0x14, 255]) && sample(frame.height - 5, [0x2d, 0x50, 0xbe, 255])
}

pub struct GuideCheck {
    step: Step,
    since: Instant,
    clicks: u16,
    wheels: u16,
    scroll_from: u16,
    leader: usize,
}

impl GuideCheck {
    pub fn start(url: &str, leader: usize, verify: bool) -> Option<Self> {
        if !verify || mellow_host::guide::port(url).is_none() {
            return None;
        }
        Some(Self {
            step: Step::Load,
            since: Instant::now(),
            clicks: 0,
            wheels: 0,
            scroll_from: 0,
            leader,
        })
    }

    pub fn advance(&mut self, scene: &mut Comparison, cx: &mut gpui::App) -> Result<bool> {
        ensure!(mellow_host::guide::port(&scene.original).is_some());
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        for pane in &mut scene.panes {
            if let Some(native) = &mut pane.native {
                native.watch_guide();
            }
        }
        if let Some(stop) = scene.stopped() {
            bail!(
                "The comparison paused in {} during {:?} ({:?}).",
                scene.panes[stop.pane].engine,
                self.step,
                stop.reason
            )
        }
        let elapsed = self.since.elapsed();
        let limit = if self.step == Step::Load { 35 } else { 6 };
        if elapsed > Duration::from_secs(limit) {
            for pane in &scene.panes {
                eprintln!("{} {:?} {:?}", pane.engine, pane.css_viewport(), pane.guide);
            }
            bail!("The guide check timed out during {:?}.", self.step);
        }
        ensure!(
            scene.leader() == self.leader,
            "The leading pane changed during the guide check."
        );
        if !scene.can_link()
            || !scene.replay.settled()
            || scene
                .panes
                .iter()
                .any(|pane| Report::current(pane).is_none())
        {
            return Ok(false);
        }
        let pane = &scene.panes[self.leader];
        let source = Report::current(pane).unwrap();
        let all = |matches: &dyn Fn(Report) -> bool| {
            scene
                .panes
                .iter()
                .all(|pane| pane.guide.is_some_and(matches))
        };
        let clicks = self.clicks;
        ensure!(
            all(&|r| r.clicks <= clicks),
            "A pane received an extra click."
        );
        // Proportional alignment can move a list even if an engine missed
        // the input. Require the site to observe one trusted wheel per step.
        ensure!(
            all(&|r| r.wheels <= self.wheels),
            "A pane received an extra wheel event."
        );
        if !all(&|r| r.wheels == self.wheels) {
            return Ok(false);
        }
        let button = (1 - clicks % 2) as usize;
        let progress = source.progress;
        let aligned = || all(&|r| r.clicked(clicks) && r.progress.abs_diff(progress) <= 10);
        let next = match self.step {
            Step::Load if clicks == 0 && all(&|r| r.clicked(0) && r.progress <= 10) => {
                if !scene.can_inspect() {
                    return Ok(false);
                }
                ensure!(
                    scene.inspect(true),
                    "Couldn’t start capturing the guide frames."
                );
                Step::Capture
            }
            Step::Capture => {
                ensure!(
                    !scene.capture_failed(),
                    "Couldn’t capture all the guide frames."
                );
                let Some(review) = scene.inspection() else {
                    return Ok(false);
                };
                for (i, pane) in scene.panes.iter().enumerate() {
                    let frame = review
                        .captured(i)
                        .context("A frame is missing from the guide check.")?;
                    ensure!(
                        pane.size
                            .accepts(mellow_host::Size::new(frame.width, frame.height))
                            && marked_frame(frame),
                        "{} didn’t show both corner colors at the expected frame size ({} × {}).",
                        pane.engine,
                        frame.width,
                        frame.height
                    );
                }
                println!("Every captured frame had the expected size and both corner colors.");
                Step::Return
            }
            Step::Return => {
                scene.exit_inspection(cx);
                Step::HoverAfterCapture
            }
            Step::Load | Step::HoverAfterCapture
                if all(&|r| r.clicked(clicks) && r.progress <= 10) =>
            {
                scene.motion(source.at(pane, button));
                Step::Hover
            }
            Step::Hover if all(&|r| r.clicked(clicks) && r.hover == button as u16 + 1) => {
                let pos = source.at(pane, button);
                self.clicks += 1;
                scene.press(self.leader, pos);
                scene.release(pos);
                Step::Click
            }
            Step::Click if all(&|r| r.clicked(clicks) && r.progress <= 10) => {
                self.scroll_from = progress;
                self.wheels += 1;
                scene.scroll(self.leader, source.at(pane, 2), 0, 720, true);
                Step::Down
            }
            // A wheel event can advance a fraction of a short list. Check
            // each intermediate stop before scrolling again. Require the
            // leader to make progress so the check cannot loop at an edge.
            Step::Down if progress > self.scroll_from && aligned() => {
                self.scroll_from = progress;
                self.wheels += 1;
                let down = progress < 990;
                scene.scroll(
                    self.leader,
                    source.at(pane, 2),
                    0,
                    if down { 720 } else { -720 },
                    true,
                );
                if down { Step::Down } else { Step::Up }
            }
            Step::Up if progress < self.scroll_from && progress > 10 && aligned() => {
                self.scroll_from = progress;
                self.wheels += 1;
                scene.scroll(self.leader, source.at(pane, 2), 0, -720, true);
                Step::Up
            }
            Step::Up if all(&|r| r.clicked(clicks) && r.progress <= 10) => {
                println!(
                    "{} led all {} panes through a hover, a click and scrolling in both directions.",
                    pane.engine,
                    scene.panes.len()
                );
                if usize::from(clicks) == scene.panes.len() {
                    return Ok(true);
                }
                self.leader = (self.leader + 1) % scene.panes.len();
                scene.resume(self.leader);
                Step::Load
            }
            _ => return Ok(false),
        };
        self.step = next;
        self.since = Instant::now();
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_report_with_visible_targets_can_trigger_an_action() {
        let text = "Guide 1 1 2 0 640 480 100 130 500 130 300 325 14";
        let report = Report::parse(text).unwrap();
        assert!(report.clicked(1));
        assert_eq!(report.wheels, 14);
        assert!(!report.clicked(3));
        for other in [
            text.replace("Guide ", ""),
            text.replace("640 480", "500 480"),
            text.replace("640 480", "640 325"),
            text.replace("2 0 ", "2 1001 "),
            text.replace("1 2 0 ", "1 3 0 "),
            text.replace("1 1 2 ", "1 2 2 "),
            format!("{text} 12"),
            text.strip_suffix(" 14").unwrap().into(),
            text.replace("325 14", "325 65536"),
            text.replace("325", "65536"),
        ] {
            assert_eq!(Report::parse(&other), None);
        }
        let duplicate = Report::parse(&text.replace("Guide 1", "Guide 2")).unwrap();
        assert!(!duplicate.clicked(1) && !duplicate.clicked(2));
    }
}
