use super::*;
use anyhow::Context;
use mellow_host::{ComparisonPort, compare::*};
use std::collections::VecDeque;

fn chromium(url: &str) -> Result<Tab> {
    let launch = mellow_host::compare_chromium;
    // The full-extension check also installs stock CEF in the sandbox
    // to check profile separation. Pick the requested engine explicitly.
    #[cfg(all(feature = "extension-tests", any(target_os = "linux", windows)))]
    let launch = if env::var_os("MELLOW_CEF_UBO").is_some() {
        mellow_host::compare_chromium_ubo
    } else {
        launch
    };
    let host = launch(url.into(), Size::new(720, 460))?;
    assert!(!host.can_inspect());
    assert!(!host.can_request_capture());
    Ok(Tab { host, seen: vec![] })
}

// A resize can be coalesced in the pipe. A quick reversal of zoom can
// likewise leave exactly the previous pixels. Both actions still need
// a fresh paint before a comparison can target the view again.
pub(super) fn check_viewport_return(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    let mut tab = open(&format!("{}/busy", site.origin))?;
    tab.title("Ready")?;
    let color = [0xd0, 0x70, 0x14, 0xff];
    tab.painted(color)?;
    let settle = |tab: &Tab| {
        thread::sleep(Duration::from_millis(450));
        drop(tab.host.take_frame());
    };
    settle(&tab);
    tab.host.send(Input::Resize(Size::new(721, 460)));
    tab.host.send(Input::Resize(Size::new(720, 460)));
    tab.painted(color)
        .context("No frame after reversing resize")?;
    settle(&tab);
    tab.host.web(A::Zoom(110));
    tab.host.web(A::Zoom(100));
    tab.painted(color)
        .context("No frame after reversing zoom")?;
    Ok(())
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn chromium_viewport_return() -> Result<()> {
    check_viewport_return(chromium)
}

#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_viewport_return() -> Result<()> {
    check_viewport_return(Tab::gecko)
}

struct Pair {
    tabs: [Tab; 2],
    ports: [ComparisonPort; 2],
    replay: Replay,
    start: Instant,
}

impl Pair {
    fn new(url: &str) -> Result<Self> {
        Self::with_samples(url, 0, [[0xd0, 0x70, 0x14, 0xff]; 2])
    }

    fn with_samples(url: &str, pixel: usize, colors: [[u8; 4]; 2]) -> Result<Self> {
        let started = Instant::now();
        let mut tabs = [chromium(url)?, Tab::gecko(url)?];
        for ((tab, bgra), engine) in tabs.iter_mut().zip(colors).zip(["Chromium", "Gecko"]) {
            tab.address(url, true).with_context(|| {
                // Both helpers start before the first wait. Inspect the remaining
                // surface only on failure, so the paint check still sees it.
                format!(
                    "{engine} initial address after {} ms, frame ready {}",
                    started.elapsed().as_millis(),
                    tab.host.take_surface().is_some()
                )
            })?;
            tab.paint(|f| f.pixels.get(pixel * 4..pixel * 4 + 4) == Some(bgra.as_slice()))
                .with_context(|| format!("{engine} initial paint"))?;
            tab.host.web(A::Focus(true));
        }
        Ok(Self {
            tabs,
            ports: Default::default(),
            replay: Replay::new(2, 0).unwrap(),
            start: Instant::now(),
        })
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn wait_reply(&mut self, lane: usize, probe: Probe) -> Result<Reply> {
        let tab = &mut self.tabs[lane];
        let start = Instant::now();
        loop {
            tab.seen.extend(tab.host.events());
            if let Some(i) = tab
                .seen
                .iter()
                .position(|v| matches!(v,E::Compared(r) if r.id()==probe.id))
                && let E::Compared(r) = tab.seen.remove(i)
            {
                return Ok(r);
            }
            if let Some(reason) = tab.host.error() {
                bail!("pane {lane} stopped: {reason}")
            };
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "No reply in pane {lane} for {probe:?}, events {:?}",
                tab.seen
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn perform(&mut self, commands: Vec<Instruction>) -> Result<()> {
        let mut queue = VecDeque::from(commands);
        while let Some(Instruction { pane, command }) = queue.pop_front() {
            self.ports[pane].send(&mut *self.tabs[pane].host, Size::new(720, 460), command);
            if let Command::Inspect(p) = command {
                let reply = self.wait_reply(pane, p)?;
                queue.extend(self.replay.answer(self.now(), pane, reply));
            }
        }
        Ok(())
    }

    fn send(&mut self, at: Point, action: Action) -> Result<()> {
        let commands = self
            .replay
            .input(self.now(), self.replay.leader(), Gesture { at, action });
        self.perform(commands)?;
        // The shell keeps polling after a release while a pane finishes
        // applying focus. Do not send another press to make it progress.
        if action == Action::Release {
            let start = Instant::now();
            while !self.replay.settled() && self.replay.stopped().is_none() {
                ensure!(
                    start.elapsed() < Duration::from_secs(2),
                    "Linked input did not settle after the pointer release."
                );
                thread::sleep(Duration::from_millis(8));
                let commands = self.replay.tick(self.now());
                self.perform(commands)?;
            }
        }
        Ok(())
    }

    fn apply(&mut self, x: f64, y: f64, action: Action) -> Result<()> {
        self.send(Point::from_ratio(x, y).unwrap(), action)?;
        ensure!(
            self.replay.stopped().is_none(),
            "Stopped {:?} on {action:?} at {x},{y}",
            self.replay.stopped()
        );
        Ok(())
    }

    fn title(&mut self, value: &str) -> Result<()> {
        for tab in &mut self.tabs {
            tab.title(value)?;
        }
        Ok(())
    }

    fn offsets(&mut self) -> Result<[i16; 2]> {
        self.offsets_at(0.5, 0.65)
    }

    fn offsets_at(&mut self, x: f64, y: f64) -> Result<[i16; 2]> {
        self.positions(x, y, Purpose::ScrollY)
    }

    fn target(
        &mut self,
        pane: usize,
        at: Point,
        purpose: Purpose,
        expected: Option<Target>,
    ) -> Result<Target> {
        let probe = Probe {
            id: std::num::NonZeroU32::MAX,
            at,
            purpose,
            expected,
        };
        self.tabs[pane].host.web(A::Compare(probe));
        self.wait_reply(pane, probe)?
            .hit()
            .map(|hit| hit.target)
            .map_err(|e| anyhow::anyhow!("{purpose:?} in pane {pane}: {e:?}"))
    }

    fn positions(&mut self, x: f64, y: f64, purpose: Purpose) -> Result<[i16; 2]> {
        let at = Point::from_ratio(x, y).unwrap();
        Ok([
            self.target(0, at, purpose, None)?.offset,
            self.target(1, at, purpose, None)?.offset,
        ])
    }

    fn scroll(&mut self, dy: i16) -> Result<[i16; 2]> {
        self.wheel(0, dy)?;
        self.offsets()
    }

    fn wheel(&mut self, dx: i16, dy: i16) -> Result<()> {
        self.apply(0.5, 0.65, Action::Motion)?;
        thread::sleep(Duration::from_millis(80));
        self.apply(0.5, 0.65, Action::Wheel { dx, dy })?;
        thread::sleep(Duration::from_millis(420));
        let actions = self.replay.tick(self.now());
        ensure!(!actions.is_empty());
        self.perform(actions)?;
        ensure!(
            self.replay.stopped().is_none(),
            "{:?}",
            self.replay.stopped()
        );
        Ok(())
    }

    fn change_leader(&mut self, pane: usize) {
        assert!(self.replay.stop(0, Reason::Paused).is_empty());
        assert!(self.replay.resume(pane));
    }
}

// Use the same positions and page reports as Mellow Checks on Android.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Chromium and Gecko"]
async fn mobile_linked_input() -> Result<()> {
    let site = mellow_probe::Probe::start().await?;
    let (_, url) = site.linked();
    let mut pair = Pair::with_samples(
        &url,
        46 * 720 + 180,
        [[0x4d, 0x55, 0x23, 0xff], [0x8a, 0x46, 0x63, 0xff]],
    )?;
    pair.title("Linked 0 top")?;
    for (leader, taps, before, swipe_y, dy, after) in [
        (0, 1, "top", 0.92, 600, "bottom"),
        (1, 2, "bottom", 0.47, -600, "top"),
    ] {
        pair.change_leader(leader);
        pair.apply(0.25, 0.2, Action::Press)?;
        pair.apply(0.25, 0.2, Action::Release)?;
        pair.title(&format!("Linked {taps} {before}"))?;
        let at = Point::from_ratio(0.5, swipe_y).unwrap();
        ensure!(
            pair.target(0, at, Purpose::Hover, None)?.node
                != pair.target(1, at, Purpose::Hover, None)?.node,
            "Expected the panes to hit different rows with the list at the {before} (y={swipe_y})"
        );
        // A genuine swipe compares lists. A tap still needs the exact row.
        let start = pair.target(leader, at, Purpose::PanY, None)?;
        let other = pair.target(1 - leader, at, Purpose::PanY, Some(start))?;
        assert_eq!(start.matches(other), Ok(()));
        assert_eq!(start.offset, other.offset);
        assert_eq!(
            start.node,
            pair.target(leader, at, Purpose::ScrollY, None)?.node
        );
        pair.scroll(dy)?;
        pair.title(&format!("Linked {taps} {after}"))?;
        pair.send(Point::from_ratio(0.75, 0.2).unwrap(), Action::Press)?;
        assert_eq!(
            pair.replay.stopped(),
            Some(Stopped {
                pane: leader,
                reason: Reason::Sensitive
            })
        );
    }
    for leader in 0..2 {
        pair.change_leader(leader);
        pair.send(Point::from_ratio(0.25, 0.2).unwrap(), Action::Press)?;
        assert_eq!(
            pair.replay.stopped(),
            Some(Stopped {
                pane: 1 - leader,
                reason: Reason::Control
            })
        );
    }
    pair.change_leader(0);
    let at = Point::from_ratio(0.75, 0.2).unwrap();
    let requests = pair.replay.sample_text(pair.now(), 0, at);
    pair.perform(requests)?;
    assert!(pair.replay.stopped().is_none());
    pair.title("Sample inserted")?;
    thread::sleep(Duration::from_millis(180));
    for tab in &mut pair.tabs {
        tab.seen.extend(tab.host.events());
        assert!(!tab.seen.iter().any(|e| {
            matches!(e, E::Title { title, .. } if title == "Field touched" || title == "Button touched" || title == "Wrong sample")
        }));
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn mirrored_actions() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/compare", site.origin);
    let mut pair = Pair::new(&url)?;
    for (i, x) in [0.19, 0.63].into_iter().enumerate() {
        if i > 0 {
            pair.change_leader(i);
            for tab in &mut pair.tabs {
                tab.host.web(A::Zoom(125));
            }
            pair.title("Resized")?;
            thread::sleep(Duration::from_millis(150));
        }
        pair.apply(x, 0.15, Action::Motion)?;
        pair.title("Hovered")?;
        pair.apply(x, 0.15, Action::Press)?;
        pair.apply(x, 0.15, Action::Release)?;
        pair.title(&format!("Clicked {}", i + 1))?;
        for tab in &mut pair.tabs {
            tab.address(&format!("{url}#ship{}", i + 1), true)?;
        }
        pair.apply(0.2, 0.36, Action::Press)?;
        pair.apply(0.75, 0.36, Action::Motion)?;
        pair.apply(0.75, 0.36, Action::Release)?;
        pair.title(&format!("Dragged {}", i + 1))?;
        let [a, b] = pair.scroll(240)?;
        ensure!(a > 0 && b > 0 && a.abs_diff(b) < 120, "Down {a} {b}");
        pair.title("Nested")?;
        let [c, d] = pair.scroll(-500)?;
        ensure!(c < a && d < b && c.abs_diff(d) < 120, "Up {c} {d}");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_checks_buttons_inside_a_privacy_dialog() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/privacy", site.origin);
    let mut pair = Pair::new(&url)?;
    pair.title("Privacy")?;
    // The projected point on the other page hits empty dialog space.
    // Both the hovered and the pressed button have to be found again.
    for (leader, x) in [(0, 0.22), (1, 0.72)] {
        pair.change_leader(leader);
        pair.apply(x, 0.7, Action::Motion)?;
        if leader == 0 {
            pair.title("Options")?;
        }
        pair.apply(x, 0.7, Action::Press)?;
        pair.apply(x, 0.7, Action::Release)?;
        pair.title(&format!("Choice {}", leader + 1))?;
    }
    // The same id now has opposite meanings. No third click may run.
    pair.send(Point::from_ratio(0.72, 0.7).unwrap(), Action::Press)?;
    ensure!(
        pair.replay
            .stopped()
            .is_some_and(|s| matches!(s.reason, Reason::Control | Reason::Focus))
    );
    for (pane, marker) in pair.tabs.iter_mut().zip(["two", "one"]) {
        pane.host.web(A::Load(url.clone()));
        pane.title(&format!("choice={marker} 2"))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_hover_tracks_wrapped_content() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/wrapping", site.origin))?;
    // The opening paragraph is one line in Chromium and two in Gecko.
    // The same coordinates land on an adjacent paragraph in the other pane.
    pair.apply(0.1, 70.0 / 460.0, Action::Motion)?;
    pair.title("East shore")?;
    // The link fits on one line in Chromium. The equivalent point in
    // Gecko's bounding box lands on the text to the left of the first line.
    let link = Point::from_ratio(180.0 / 720.0, 219.0 / 460.0).unwrap();
    pair.send(link, Action::Motion)?;
    pair.tabs[0].title("Trail 1")?;
    pair.tabs[1].title("Trail 2")?;
    pair.change_leader(1);
    pair.apply(0.1, 98.0 / 460.0, Action::Motion)?;
    pair.title("East shore")?;
    pair.change_leader(0);
    pair.send(link, Action::Press)?;
    assert_eq!(
        pair.replay.stopped(),
        Some(Stopped {
            pane: 1,
            reason: Reason::Layout
        })
    );
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn unsafe_or_mismatched_target_stops_both_panes() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/compare", site.origin))?;
    for p in 0..2 {
        for (x, why) in [
            (0.23, Reason::Sensitive),
            (0.52, Reason::Control),
            (0.84, Reason::Sensitive),
        ] {
            pair.change_leader(p);
            pair.send(Point::from_ratio(x, 0.9).unwrap(), Action::Press)?;
            let expected = Stopped {
                pane: if why == Reason::Control { 1 - p } else { p },
                reason: why,
            };
            assert_eq!(pair.replay.stopped(), Some(expected), "{x} {p}");
            pair.send(Point::from_ratio(x, 0.9).unwrap(), Action::Release)?;
        }
    }
    thread::sleep(Duration::from_millis(150));
    for tab in &mut pair.tabs {
        tab.seen.extend(tab.host.events());
        assert!(!tab.seen.iter().any(|e|matches!(e,E::Title{title,..} if matches!(title.as_str(),"Wrong control"|"Submitted"))));
    }
    Ok(())
}
#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_checks_live_toggle_state_before_dispatching_a_press() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/compare#states", site.origin))?;
    for leader in 0..2 {
        // A checkbox, an expander and a button inside a disabled fieldset
        // all have the same IDs and labels in the two panes.
        for x in [0.23, 0.52, 0.84] {
            pair.change_leader(leader);
            let at = Point::from_ratio(x, 0.9).unwrap();
            pair.send(at, Action::Press)?;
            assert_eq!(
                pair.replay.stopped(),
                Some(Stopped {
                    pane: 1 - leader,
                    reason: Reason::Control,
                }),
                "x={x} leader={leader}"
            );
            pair.send(at, Action::Release)?;
        }
    }
    pair.change_leader(0);
    pair.apply(0.2, 0.15, Action::Press)?;
    pair.apply(0.2, 0.15, Action::Release)?;
    pair.title("Clicked 1")?;
    for tab in &pair.tabs {
        assert!(
            !tab.seen
                .iter()
                .any(|e| { matches!(e, E::Title { title, .. } if title == "Wrong control") })
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_follows_the_visible_row_across_different_list_layouts() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/compare#berths", site.origin))?;
    for (leader, expected) in [(0, 16384_u16), (1, 49151)] {
        pair.change_leader(leader);
        let [a, b] = pair.scroll(120)?;
        ensure!(
            a.abs_diff(b) > 4000,
            "Unexpected proportional scroll {a} {b}"
        );
        pair.title(&format!("Wheel {}", leader + 1))?;
        for i in [0, 1] {
            let probe = Probe {
                id: std::num::NonZeroU32::MAX,
                purpose: Purpose::AlignY,
                at: Point::from_ratio(0.5, 0.65).unwrap(),
                expected: None,
            };
            pair.tabs[i].host.web(A::Compare(probe));
            let hit = pair
                .wait_reply(i, probe)?
                .hit()
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let anchor = hit.target.anchor.context("No visible row")?;
            ensure!(anchor.item.abs_diff(expected) < 1100, "Pane {i} {anchor:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_keeps_the_visible_row_when_the_lead_returns_at_another_zoom() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/compare#berths", site.origin))?;
    let at = Point::from_ratio(0.5, 0.65).unwrap();
    let mut zoom = 100;
    // Each engine scrolls to its own part of the row. Every handover must
    // replace the position left by the other leader, at both zoom levels.
    for (i, (percent, leader)) in [(100, 0), (125, 1), (125, 0), (100, 1), (100, 0)]
        .into_iter()
        .enumerate()
    {
        let step = format!("step {i}, pane {leader} leading at {percent}%");
        if percent != zoom {
            // As in the shell, zooming drops the pending scroll recheck.
            let lead = pair.replay.leader();
            assert!(pair.replay.invalidate(lead, Reason::Layout).is_empty());
            assert!(pair.replay.settled(), "{step}");
            for (tab, port) in pair.tabs.iter_mut().zip(&mut pair.ports) {
                port.reset();
                tab.host.web(A::Zoom(percent));
            }
            pair.title("Resized")?;
            thread::sleep(Duration::from_millis(150));
            zoom = percent;
        }
        pair.change_leader(leader);
        pair.wheel(0, 120).context(step.clone())?;
        pair.title(&format!("Wheel {}", i + 1))?;
        let expected = [16384_u16, 49151][leader];
        for pane in [0, 1] {
            let anchor = pair
                .target(pane, at, Purpose::AlignY, None)?
                .anchor
                .with_context(|| format!("No visible row in pane {pane}, {step}"))?;
            ensure!(
                anchor.item.abs_diff(expected) < 1100,
                "Pane {pane}, {step}: {anchor:?}"
            );
            let extra = format!("Wheel {}", i + 2);
            ensure!(
                !pair.tabs[pane]
                    .seen
                    .iter()
                    .any(|e| matches!(e, E::Title { title, .. } if *title == extra)),
                "Pane {pane} got a second wheel, {step}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_keeps_scrolling_the_page_when_a_list_moves_under_the_pointer() -> Result<()> {
    let site = Site::new(String::new())?;
    for (leader, expected) in [(0, 6553), (1, 10158)] {
        let mut pair = Pair::new(&format!("{}/scroll-chain", site.origin))?;
        pair.change_leader(leader);
        let list = pair.scroll(120)?;
        pair.title("Page 1")?;
        ensure!(list == [0, 0], "Scrolled the list: {list:?}");
        let page = pair.offsets_at(0.06, 0.65)?;
        ensure!(
            page.iter().all(|v| v.abs_diff(expected) < 70),
            "Page positions {page:?}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_tracks_a_wheel_chained_past_the_end_of_a_list() -> Result<()> {
    let site = Site::new(String::new())?;
    for leader in [0, 1] {
        let mut pair = Pair::new(&format!("{}/scroll-chain#edge", site.origin))?;
        pair.change_leader(leader);
        ensure!(pair.offsets()? == [32767, 32767]);
        pair.scroll(120)?;
        pair.title("List 1")?;
        let [a, b] = pair.offsets_at(0.06, 0.65)?;
        ensure!(
            a > 0 && b > 0 && a.abs_diff(b) < 70,
            "Page positions {a} {b}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_tracks_a_wheel_chained_past_the_end_of_a_row() -> Result<()> {
    let site = Site::new(String::new())?;
    for leader in [0, 1] {
        let mut pair = Pair::new(&format!("{}/scroll-chain#across", site.origin))?;
        pair.change_leader(leader);
        ensure!(pair.positions(0.5, 0.65, Purpose::ScrollX)? == [32767, 32767]);
        pair.wheel(120, 0)?;
        pair.title("List 1")?;
        let [a, b] = pair.positions(0.5, 0.16, Purpose::ScrollX)?;
        ensure!(
            a > 0 && b > 0 && a.abs_diff(b) < 70,
            "Page positions {a} {b}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and the Gecko build with the Mellow chrome module"]
fn comparison_keeps_a_late_scroll_in_sync_without_a_second_wheel() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/compare#coast", site.origin))?;
    pair.change_leader(1);
    pair.apply(0.5, 0.65, Action::Motion)?;
    thread::sleep(Duration::from_millis(80));
    pair.apply(0.5, 0.65, Action::Wheel { dx: 0, dy: 80 })?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(740) {
        let actions = pair.replay.tick(pair.now());
        pair.perform(actions)?;
        thread::sleep(Duration::from_millis(8));
    }
    ensure!(
        pair.replay.stopped().is_none(),
        "{:?}",
        pair.replay.stopped()
    );
    let [a, b] = pair.offsets()?;
    ensure!(
        b.abs_diff(13107) < 70 && a.abs_diff(b) < 70,
        "Final offsets {a} {b}"
    );
    pair.title("Wheel 1")?;
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn comparison_checks_the_control_under_the_pointer_next_to_a_scrollbar() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/gutter", site.origin))?;
    let mut clicks = 0;
    for percent in [100, 125] {
        if percent != 100 {
            for tab in &mut pair.tabs {
                tab.host.web(A::Zoom(percent));
            }
            pair.title("Resized")?;
            thread::sleep(Duration::from_millis(150));
        }
        for lane in 0..2 {
            for (x, y) in [(0.825, 0.32), (0.32, 0.825)] {
                pair.change_leader(lane);
                pair.send(Point::from_ratio(x, y).unwrap(), Action::Press)?;
                assert_eq!(
                    pair.replay.stopped(),
                    Some(Stopped {
                        pane: lane,
                        reason: Reason::Sensitive
                    }),
                    "pane {lane} at {percent}% over {x},{y}"
                );
            }
            pair.change_leader(lane);
            pair.apply(0.78, 0.32, Action::Press)?;
            pair.apply(0.78, 0.32, Action::Release)?;
            clicks += 1;
            pair.title(&format!("Clicked {clicks}"))?;
        }
    }
    Ok(())
}
#[test]
#[ignore = "Requires Chromium and Gecko"]
fn comparison_reads_each_css_viewport_at_the_active_zoom() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/gutter", site.origin))?;
    for (percent, width, height) in [(100, 720, 460), (125, 576, 368), (100, 720, 460)] {
        for lane in 0..2 {
            let tab = &mut pair.tabs[lane];
            tab.host.web(A::Zoom(percent));
            let started = Instant::now();
            loop {
                let question = pair.replay.viewport().unwrap();
                pair.tabs[lane].host.web(A::Compare(question));
                let reply = pair.wait_reply(lane, question)?;
                if matches!(reply, Reply::Viewport { viewport, .. }
                    if viewport.width.get() == width && viewport.height.get() == height)
                {
                    break;
                }
                ensure!(
                    started.elapsed() < Duration::from_secs(2),
                    "{lane} at {percent}% reported {reply:?}"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
        pair.apply(0.78, 0.32, Action::Motion)?;
    }
    Ok(())
}
#[test]
#[ignore = "Requires Gecko"]
fn gecko_reports_whole_css_pixels_for_a_fractional_pane() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/gutter", site.origin);
    let mut tab = Tab::gecko_at(&url, Size::new(347, 720))?;
    tab.address(&url, true)?;
    tab.paint(|f| f.pixels[0..4] == [0xd0, 0x70, 0x14, 0xff])?;
    tab.host.web(A::Zoom(125));
    tab.title("Resized")?;
    thread::sleep(Duration::from_millis(100));
    let query = Replay::new(2, 0).unwrap().viewport().unwrap();
    tab.host.web(A::Compare(query));
    tab.wait(|e| {
        matches!(e, E::Compared(Reply::Viewport { id, viewport })
        if *id == query.id && viewport.width.get() == 278 && viewport.height.get() == 576)
    })
}
#[test]
#[ignore = "Requires Chromium and Gecko"]
fn comparison_checks_both_fields_before_inserting_a_sample() -> Result<()> {
    let a = Site::new(String::new())?;
    let mut pair = Pair::new(&format!("{}/sample", a.origin))?;
    let submit = |pair: &mut Pair, x, y| {
        let at = Point::from_ratio(x, y).unwrap();
        let requests = pair
            .replay
            .sample_text(pair.now(), pair.replay.leader(), at);
        pair.perform(requests)
    };
    pair.title("Search")?;
    // One populated field, then a password field. In both cases not
    // even a beforeinput event should reach the first, empty control.
    for (x, expected) in [(0.23, 1), (0.73, 0)] {
        pair.change_leader(0);
        submit(&mut pair, x, 0.78)?;
        assert_eq!(
            pair.replay.stopped(),
            Some(Stopped {
                pane: expected,
                reason: Reason::Sensitive
            })
        );
    }
    for (leader, x, y, title) in [(0, 0.23, 0.18, "Sample 1 1"), (1, 0.54, 0.48, "Sample 2 2")] {
        pair.change_leader(leader);
        submit(&mut pair, x, y)?;
        assert_eq!(pair.replay.stopped(), None);
        assert!(pair.replay.settled());
        pair.title(title)?;
        submit(&mut pair, x, y)?;
        assert_eq!(
            pair.replay.stopped(),
            Some(Stopped {
                pane: leader,
                reason: Reason::Sensitive
            })
        );
    }
    Ok(())
}
