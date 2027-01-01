//! Local, headless input for the disposable site comparison. Every action
//! goes through the same cross-engine hit tests as manual linked input.
use super::{Adapters, Comparison, Key, Link, PageSize, Reason, Rect, Stopped};
use crate::layout::Pos;
use anyhow::{Context, Result, ensure};
use gpui::{point, px};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Pixel(u16, u16);

impl Pixel {
    fn locate(self, (w, h): (u16, u16), bounds: Rect) -> Option<Pos> {
        if self.0 >= w || self.1 >= h {
            return None;
        }
        let offset = |xy: u16, extent: u16, length| {
            px((f32::from(xy) + 0.5) * f32::from(length) / f32::from(extent))
        };
        let pos = bounds.origin
            + point(
                offset(self.0, w, bounds.size.width),
                offset(self.1, h, bounds.size.height),
            );
        bounds.contains(&pos).then_some(pos)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Hover(Pixel),
    Click(Pixel),
    Sample(Pixel),
    Drag(Pixel, Pixel),
    Scroll(Pixel, i16),
    Key(Key),
    Lead(usize),
    Zoom(u16),
    Viewport(PageSize),
    Wait(u64),
    Differences { exact: bool },
}

impl Step {
    fn parse(line: &str, engines: Adapters) -> Option<Self> {
        if !line.is_ascii() || line.len() > 40 {
            return None;
        }
        let args = line.split(' ').collect::<Vec<_>>();
        let pixel = |x: &str, y: &str| Some(Pixel(x.parse().ok()?, y.parse().ok()?));
        Some(match args.as_slice() {
            ["hover", x, y] => Self::Hover(pixel(x, y)?),
            ["click", x, y] => Self::Click(pixel(x, y)?),
            ["sample", x, y] => Self::Sample(pixel(x, y)?),
            ["drag", x, y, x2, y2] => Self::Drag(pixel(x, y)?, pixel(x2, y2)?),
            ["scroll", x, y, amount] => {
                let dy = amount.parse::<i16>().ok()?;
                if !(1..=720).contains(&dy.unsigned_abs()) {
                    return None;
                }
                Self::Scroll(pixel(x, y)?, dy)
            }
            ["key", key] => Self::Key(match *key {
                "Tab" => Key::Tab,
                "BackTab" => Key::BackTab,
                "Left" => Key::Left,
                "Right" => Key::Right,
                "Up" => Key::Up,
                "Down" => Key::Down,
                "Home" => Key::Home,
                "End" => Key::End,
                _ => return None,
            }),
            ["lead", name] => Self::Lead(engines.available().position(|engine| engine == *name)?),
            ["viewport", "fit"] => Self::Viewport(PageSize::default()),
            ["viewport", width, height] => {
                Self::Viewport(PageSize::fixed(width.parse().ok()?, height.parse().ok()?)?)
            }
            ["zoom", value] => {
                let percent = value.parse().ok()?;
                (50..=200)
                    .contains(&percent)
                    .then_some(Self::Zoom(percent))?
            }
            ["differences"] => Self::Differences { exact: false },
            ["differences", "exact"] => Self::Differences { exact: true },
            ["wait", value] => {
                let ms = value.parse().ok()?;
                (1..=5000).contains(&ms).then_some(Self::Wait(ms))?
            }
            _ => return None,
        })
    }

    fn send(self, scene: &mut Comparison) -> Option<Duration> {
        let leader = scene.leader();
        let pane = &scene.panes[leader];
        let viewport = pane.css_viewport()?;
        let locate = |p: Pixel| p.locate(viewport, pane.bounds);
        match self {
            Self::Hover(at) => scene.motion(locate(at)?),
            Self::Sample(at) => {
                let pos = locate(at)?;
                scene.sample_at(pos).then_some(())?;
            }
            Self::Click(at) | Self::Drag(at, _) => {
                // Check both endpoints before even moving the pointer.
                let start = locate(at)?;
                let end = match self {
                    Self::Drag(_, end) => locate(end)?,
                    _ => start,
                };
                scene.motion(start);
                scene.press(leader, start);
                if start != end {
                    scene.motion(end);
                }
                scene.release(end);
            }
            Self::Scroll(at, dy) => scene.scroll(leader, locate(at)?, 0, dy, true),
            Self::Key(key) => scene.navigate_key(key),
            Self::Lead(next) => scene.resume(next),
            Self::Zoom(zoom) => scene.set_zoom(zoom),
            Self::Viewport(size) => scene.set_page_size(size).then_some(())?,
            Self::Wait(ms) => return Some(Duration::from_millis(ms)),
            Self::Differences { exact } => scene.inspect(exact).then_some(())?,
        }
        Some(Duration::ZERO)
    }
}

// A manual comparison can continue in the remaining panes. A script
// cannot safely send its next action after one pane missed the last one.
fn left_out(links: impl Iterator<Item = Link>) -> Option<Stopped> {
    links.enumerate().find_map(|(pane, link)| match link {
        Link::LeftOut(reason) => Some(Stopped { pane, reason }),
        Link::Linked | Link::Waiting | Link::Diverged(_) => None,
    })
}

pub struct SiteSteps {
    steps: Vec<Step>,
    sent: usize,
    since: Instant,
    earliest: Instant,
    ready: Option<Instant>,
}

impl SiteSteps {
    pub fn start(url: &str, engines: Adapters, lines: &[String]) -> Result<Option<Self>> {
        if lines.is_empty() {
            return Ok(None);
        }
        ensure!(
            mellow_host::standalone_ladybird_site(url)
                && engines.supports("Ladybird")
                && url.ends_with("/case/compare"),
            "Only the offline site comparison accepts steps."
        );
        let steps = Self::parse(lines, engines).context("Invalid comparison steps.")?;
        let since = Instant::now();
        Ok(Some(Self {
            steps,
            sent: 0,
            since,
            earliest: since,
            ready: None,
        }))
    }

    fn parse(lines: &[String], engines: Adapters) -> Option<Vec<Step>> {
        if !(1..=32).contains(&lines.len()) {
            return None;
        }
        let mut wait = 0;
        lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let step = Step::parse(line, engines)?;
                if matches!(step, Step::Differences { .. }) && index + 1 != lines.len() {
                    return None;
                }
                if let Step::Wait(ms) = step {
                    wait += ms;
                }
                (wait <= 15_000).then_some(step)
            })
            .collect()
    }

    pub fn initial_size(&self) -> PageSize {
        // Honor a first viewport step before creating any renderer. Sites
        // can choose a responsive layout only once, on their initial load.
        if let Some(Step::Viewport(size)) = self.steps.first() {
            *size
        } else {
            PageSize::default()
        }
    }

    pub fn advance(&mut self, scene: &mut Comparison) -> String {
        if !scene.site_input {
            return "failed".into();
        }
        if scene.linked()
            && let Some(stop) = left_out((0..scene.panes.len()).map(|i| scene.replay.link(i)))
        {
            scene.pause(stop.pane, stop.reason);
        }
        if let Some(stop) = scene.stopped() {
            return format!(
                "stopped {} {} {:?}",
                self.sent.max(1),
                scene.panes[stop.pane].engine,
                stop.reason
            );
        }
        // Report only the local engine names and counts. Keep page text,
        // addresses and untrusted engine version strings out of the protocol.
        if self.sent == self.steps.len()
            && matches!(self.steps.last(), Some(Step::Differences { .. }))
            && let Some(view) = scene.inspection()
        {
            use std::fmt::Write as _;
            let mut line = format!(
                "differences {} {}",
                self.sent,
                scene.panes[view.reference()].engine
            );
            for (i, pane) in scene.panes.iter().enumerate() {
                if let Some((changed, total)) = view.counts(i) {
                    let _ = write!(line, " {} {changed} {total}", pane.engine);
                }
            }
            return line;
        }
        let now = Instant::now();
        // Wait for hit tests, navigation, scroll corrections and fresh
        // viewport measurements. A short quiet period lets queued renderer
        // events reach the shell before it considers the next gesture.
        let loaded = scene.can_link()
            && scene.replay.settled()
            && scene.panes.iter().all(|p| p.css_viewport().is_some());
        if !loaded {
            self.ready = None;
            let limit = if self.sent == 0 { 35 } else { 10 };
            if self.since.elapsed() >= Duration::from_secs(limit) {
                let index = scene
                    .panes
                    .iter()
                    .position(|p| p.css_viewport().is_none())
                    .unwrap_or(scene.leader());
                scene.pause(index, Reason::Timeout);
            }
        } else if now >= self.earliest
            && self.ready.get_or_insert(now).elapsed() >= Duration::from_millis(250)
        {
            let Some(step) = self.steps.get(self.sent) else {
                return format!("complete {}", self.sent);
            };
            self.sent += 1;
            self.ready = None;
            self.since = now;
            if let Some(wait) = step.send(scene) {
                self.earliest = now + wait;
            } else {
                scene.pause(scene.leader(), Reason::Layout);
            }
        }
        format!("progress {}", self.sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::rect;

    #[test]
    fn a_script_stops_at_the_first_excluded_pane_with_its_own_reason() {
        for reason in [Reason::Sensitive, Reason::Control, Reason::Drag] {
            let links = [
                Link::Linked,
                Link::Waiting,
                Link::LeftOut(reason),
                Link::LeftOut(Reason::Page),
            ];
            assert_eq!(
                left_out(links.into_iter()),
                Some(Stopped { pane: 2, reason })
            );
        }
    }

    #[test]
    fn a_pending_match_or_a_missed_cookie_choice_does_not_stop_a_script() {
        let links = [Link::Waiting, Link::Diverged(Reason::Control), Link::Linked];
        assert_eq!(left_out(links.into_iter()), None);
    }

    #[test]
    fn use_centres_in_the_leaders_viewport_even_at_fractional_zoom() {
        let b = rect(230., 6., 500., 300.);
        assert_eq!(
            Pixel(0, 0).locate((400, 240), b),
            Some(point(px(230.625), px(6.625)))
        );
        assert_eq!(
            Pixel(399, 239).locate((400, 240), b),
            Some(point(px(729.375), px(305.375)))
        );
        assert!(Pixel(400, 0).locate((400, 240), b).is_none());
        assert!(Pixel(0, 240).locate((400, 240), b).is_none());
    }

    #[test]
    fn gestures_have_no_general_keyboard_or_script_channel() {
        let engines = Adapters(10);
        let parse = |s| Step::parse(s, engines);
        assert_eq!(parse("lead Gecko"), Some(Step::Lead(0)));
        assert_eq!(parse("lead Ladybird"), Some(Step::Lead(1)));
        assert_eq!(parse("key Tab"), Some(Step::Key(Key::Tab)));
        assert_eq!(
            parse("viewport fit"),
            Some(Step::Viewport(PageSize::default()))
        );
        assert_eq!(
            parse("viewport 390 844"),
            Some(Step::Viewport(PageSize::fixed(390, 844).unwrap()))
        );
        assert_eq!(
            parse("differences"),
            Some(Step::Differences { exact: false })
        );
        assert_eq!(
            parse("differences exact"),
            Some(Step::Differences { exact: true })
        );
        assert!(SiteSteps::parse(&["differences".into(), "click 1 5".into()], engines).is_none());
        assert!(
            SiteSteps::parse(&["click 1 5".into(), "differences exact".into()], engines).is_some()
        );
        assert_eq!(
            parse("scroll 0 250 -720"),
            Some(Step::Scroll(Pixel(0, 250), -720))
        );
        assert_eq!(
            parse("drag 2 3 45 67"),
            Some(Step::Drag(Pixel(2, 3), Pixel(45, 67)))
        );
        assert_eq!(parse("sample 27 82"), Some(Step::Sample(Pixel(27, 82))));
        for bad in [
            "sample 42",
            "sample 27 82 text",
            "sample 1 65536",
            "lead Chromium",
            "differences raw",
            "key Enter",
            "key X",
            "key Ctrl+V",
            "click 1 1\nclick 2 2",
            "scroll 1 2 -32768",
            "scroll 1 2 0",
            "scroll 1 2 721",
            "zoom 30",
            "viewport",
            "viewport fit 300",
            "viewport 900",
            "viewport 159 480",
            "viewport 200 119",
            "viewport 0 65536",
            "viewport 1920 1201",
            "viewport 360 900 1",
            "wait 5001",
            "wait 0",
            "hover -1 0",
            "drag 1 2 3",
            "click 65536 2",
            "text test",
            "click 1 1 extra",
            "hover 23 ２",
            "wait 1;exit",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert!(SiteSteps::parse(&vec!["wait 5000".into(); 3], engines).is_some());
        assert!(SiteSteps::parse(&vec!["wait 5000".into(); 4], engines).is_none());
        assert!(SiteSteps::parse(&vec!["key Up".into(); 33], engines).is_none());
        assert!(SiteSteps::start("https://example.org", engines, &["click 1 2".into()]).is_err());
    }
}
