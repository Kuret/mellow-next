//! A read-only view of the latest presented frame from each engine.
//! The live hosts keep draining events. No files, clipboard or sync.
use super::{App, Arc, Comparison, Pane, RenderImage, Web, image};
use mellow_host::compare::{Pixels, differences};

struct Highlight {
    frame: Arc<RenderImage>,
    changed: u32,
    compared: u32,
}

struct Still {
    frame: Arc<RenderImage>,
    viewport: Option<(u16, u16)>,
    highlight: Option<Highlight>,
}

// A native WebKit pane paints into its own view. Freeze its peers at
// request time and only accept a reply from this document and layout.
pub(super) struct Gathering {
    requested: std::time::Instant,
    lane: usize,
    generation: u64,
    size: mellow_host::Size,
    reply: std::sync::mpsc::Receiver<Option<mellow_host::Frame>>,
    stills: Vec<Still>,
    viewport: Option<(u16, u16)>,
    reference: usize,
    exact: bool,
}

impl Pane {
    fn snapshot_generation(&self) -> Option<u64> {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &self.native {
            return view.snapshot_generation(self.size);
        }
        None
    }

    fn snapshot(&self) -> Option<std::sync::mpsc::Receiver<Option<mellow_host::Frame>>> {
        #[cfg(all(target_os = "macos", feature = "native-webkit"))]
        if let Some(view) = &self.native {
            return view.snapshot(self.size);
        }
        None
    }
}

impl Gathering {
    fn start(
        panes: &[Pane],
        lane: usize,
        reference: usize,
        exact: bool,
        generation: u64,
        reply: std::sync::mpsc::Receiver<Option<mellow_host::Frame>>,
    ) -> Option<Self> {
        let native = panes.get(lane).filter(|p| p.comparable())?;
        let stills = panes
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != lane)
            .map(|(_, pane)| Still::collect(pane))
            .collect::<Option<_>>()?;
        Some(Self {
            requested: std::time::Instant::now(),
            lane,
            generation,
            size: native.size,
            reply,
            stills,
            viewport: native.css_viewport(),
            reference,
            exact,
        })
    }

    fn poll(
        &mut self,
        generation: Option<u64>,
        now: std::time::Instant,
    ) -> std::task::Poll<Option<Inspection>> {
        use std::{sync::mpsc::TryRecvError, task::Poll};
        if generation != Some(self.generation)
            || now.saturating_duration_since(self.requested) >= std::time::Duration::from_secs(2)
        {
            return Poll::Ready(None);
        }
        let captured = match self.reply.try_recv() {
            Err(TryRecvError::Empty) => return Poll::Pending,
            Ok(Some(frame)) if self.size.accepts(frame.size) => frame,
            _ => return Poll::Ready(None),
        };
        let w = captured.size.width();
        let h = captured.size.height();
        if captured.pixels.len() != (w * h * 4) as usize {
            return Poll::Ready(None);
        }
        let Some(frame) = image(w, h, captured.pixels) else {
            return Poll::Ready(None);
        };
        let mut stills = std::mem::take(&mut self.stills);
        stills.insert(
            self.lane,
            Still {
                frame,
                viewport: self.viewport,
                highlight: None,
            },
        );
        Poll::Ready(Inspection::from_stills(stills, self.reference, self.exact))
    }
}

impl Still {
    fn collect(pane: &Pane) -> Option<Self> {
        if !pane.comparable() {
            return None;
        }
        Some(Self {
            frame: pane.image.clone()?,
            viewport: pane.css_viewport(),
            highlight: None,
        })
    }
}

pub struct Inspection {
    stills: Vec<Still>,
    reference: usize,
    exact: bool,
    originals: bool,
}

fn pixels(image: &RenderImage) -> Option<Pixels<'_>> {
    let size = image.size(0);
    Some(Pixels {
        width: size.width.into(),
        height: size.height.into(),
        bgra: image.as_bytes(0)?,
    })
}

impl Inspection {
    fn capture(panes: &[Pane], reference: usize, exact: bool) -> Option<Self> {
        let stills = panes
            .iter()
            .map(Still::collect)
            .collect::<Option<Vec<_>>>()?;
        Self::from_stills(stills, reference, exact)
    }

    fn from_stills(stills: Vec<Still>, reference: usize, exact: bool) -> Option<Self> {
        let mut captured = Self {
            stills,
            reference,
            exact: false,
            originals: false,
        };
        captured.mark(reference, exact, |_| {})?;
        Some(captured)
    }

    fn mark(
        &mut self,
        reference: usize,
        exact: bool,
        mut release: impl FnMut(Arc<RenderImage>),
    ) -> Option<()> {
        let source = pixels(&self.stills.get(reference)?.frame)?;
        let mut maps = Vec::with_capacity(self.stills.len());
        for (i, still) in self.stills.iter().enumerate() {
            if i == reference {
                maps.push(None);
                continue;
            }
            let diff = differences(source, pixels(&still.frame)?, if exact { 0 } else { 15 })?;
            maps.push(Some(Highlight {
                frame: image(diff.width, diff.height, diff.bgra)?,
                changed: diff.changed,
                compared: diff.compared,
            }));
        }
        for (still, highlight) in self.stills.iter_mut().zip(maps) {
            if let Some(old) = std::mem::replace(&mut still.highlight, highlight) {
                release(old.frame);
            }
        }
        self.reference = reference;
        self.exact = exact;
        Some(())
    }

    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
    pub(super) fn captured(&self, index: usize) -> Option<Pixels<'_>> {
        pixels(&self.stills.get(index)?.frame)
    }

    pub fn reference(&self) -> usize {
        self.reference
    }

    pub fn exact(&self) -> bool {
        self.exact
    }

    pub fn originals(&self) -> bool {
        self.originals
    }

    pub fn frame(&self, index: usize) -> Arc<RenderImage> {
        let still = &self.stills[index];
        if !self.originals
            && let Some(map) = &still.highlight
        {
            return map.frame.clone();
        }
        still.frame.clone()
    }

    pub fn viewport(&self, index: usize) -> Option<(u16, u16)> {
        self.stills[index].viewport
    }

    pub fn counts(&self, index: usize) -> Option<(u32, u32)> {
        let map = self.stills.get(index)?.highlight.as_ref()?;
        Some((map.changed, map.compared))
    }
}

impl Comparison {
    pub fn inspection(&self) -> Option<&Inspection> {
        self.inspection.as_ref()
    }

    pub fn inspecting(&self) -> bool {
        self.gathering.is_some() || self.inspection.is_some()
    }

    pub fn capture_failed(&self) -> bool {
        self.capture_failed
    }

    /// Every pane can take part. A click or scroll may still be on its way
    /// to one of them.
    pub fn can_inspect(&self) -> bool {
        !self.inspecting()
            && self.pressed.is_none()
            && self
                .panes
                .iter()
                .all(|p| p.comparable() && (p.image.is_some() || p.snapshot_generation().is_some()))
    }

    pub(super) fn poll_capture(&mut self, now: std::time::Instant) -> bool {
        if let Some((exact, since)) = self.inspect_soon
            && (self.replay.settled()
                || now.saturating_duration_since(since) > std::time::Duration::from_secs(4))
        {
            self.inspect_soon = None;
            self.capture_failed = !self.replay.settled() || !self.inspect(exact);
            return true;
        }
        let Some(pending) = &mut self.gathering else {
            return false;
        };
        let generation = self
            .panes
            .get(pending.lane)
            .filter(|_| self.panes.iter().all(Pane::comparable))
            .and_then(Pane::snapshot_generation);
        let std::task::Poll::Ready(snapshot) = pending.poll(generation, now) else {
            return false;
        };
        self.gathering = None;
        self.finish_capture(snapshot);
        true
    }

    /// Capture once every pane has caught up. Give up quietly if one of
    /// them keeps looking for a control.
    pub fn inspect(&mut self, exact: bool) -> bool {
        if !self.can_inspect() {
            return false;
        }
        self.sample_armed = false;
        self.capture_failed = false;
        if !self.replay.settled() {
            self.inspect_soon = Some((exact, std::time::Instant::now()));
            return true;
        }
        if let Some(index) = self.panes.iter().position(|p| p.image.is_none()) {
            let pane = &self.panes[index];
            self.gathering = pane.snapshot_generation().and_then(|generation| {
                Gathering::start(
                    &self.panes,
                    index,
                    self.leader(),
                    exact,
                    generation,
                    pane.snapshot()?,
                )
            });
            self.capture_failed = self.gathering.is_none();
            return !self.capture_failed;
        }
        self.finish_capture(Inspection::capture(&self.panes, self.leader(), exact))
    }

    fn finish_capture(&mut self, snapshot: Option<Inspection>) -> bool {
        let Some(snapshot) = snapshot else {
            self.capture_failed = true;
            return false;
        };
        self.inspection = Some(snapshot);
        self.char_key = None;
        let previous = self.pointer.take();
        let linked = self.linked();
        for (i, pane) in self.panes.iter_mut().enumerate() {
            if previous.is_some_and(|p| linked || p == i) {
                pane.port.reset();
                pane.web(Web::Leave);
            }
            pane.text_focus.reset();
        }
        true
    }

    pub fn select_reference(&mut self, index: usize, exact: bool, cx: &mut App) {
        if let Some(view) = &mut self.inspection
            && (view.reference != index || view.exact != exact)
        {
            view.mark(index, exact, |image| cx.drop_image(image, None));
        }
    }

    pub fn toggle_originals(&mut self) {
        if let Some(view) = &mut self.inspection {
            view.originals = !view.originals;
        }
    }

    pub fn exit_inspection(&mut self, cx: &mut App) {
        self.gathering = None;
        self.capture_failed = false;
        if let Some(view) = self.inspection.take() {
            for (still, pane) in view.stills.into_iter().zip(&self.panes) {
                if let Some(map) = still.highlight {
                    cx.drop_image(map.frame, None);
                }
                // A captured original may have been painted again since
                // the live page retired that image from GPUI's cache.
                if pane.image.as_ref() != Some(&still.frame) {
                    cx.drop_image(still.frame, None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::rect;
    use mellow_host::compare::Viewport;

    fn pane(value: u8) -> Pane {
        let mut pane = Pane::new(
            "Test",
            Some(""),
            rect(0., 0., 320., 460.),
            1.,
            false,
            Default::default(),
            None,
        );
        pane.shared = true;
        pane.loading = false;
        pane.failed = false;
        pane.image = image(1, 1, vec![value, 128, 128, 255]);
        pane.awaiting_frame = false;
        pane.measurement.size = Some(Viewport {
            width: 320.try_into().unwrap(),
            height: 434.try_into().unwrap(),
        });
        pane
    }

    fn sample(value: u8) -> mellow_host::Frame {
        mellow_host::Frame {
            size: mellow_host::Size::new(160, 120),
            pixels: [value, 128, 128, 255].repeat(160 * 120),
        }
    }

    fn queued() -> (
        Gathering,
        std::sync::mpsc::SyncSender<Option<mellow_host::Frame>>,
    ) {
        let mut panes = [pane(32), pane(17), pane(5)];
        for (i, p) in panes.iter_mut().enumerate() {
            let frame = sample(if i == 2 { 90 } else { 45 });
            p.size = frame.size;
            // The test transport emulates a presented native view with
            // an image. Only the later callback may contribute its pixels.
            p.image = image(160, 120, frame.pixels);
            p.measurement.size = Some(Viewport {
                width: 160.try_into().unwrap(),
                height: 120.try_into().unwrap(),
            });
        }
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let gathering = Gathering::start(&panes, 1, 1, false, 5, receive).unwrap();
        panes[0].image = None;
        (gathering, send)
    }

    #[test]
    fn native_capture_returns_to_its_original_position_in_the_comparison() {
        let (mut pending, send) = queued();
        assert!(pending.poll(Some(5), pending.requested).is_pending());
        send.send(Some(sample(46))).unwrap();
        let std::task::Poll::Ready(Some(view)) = pending.poll(Some(5), pending.requested) else {
            panic!("expected the completed comparison")
        };
        assert_eq!(view.counts(0), Some((0, 160 * 120)));
        assert_eq!(view.counts(1), None);
        assert_eq!(view.counts(2), Some((160 * 120, 160 * 120)));
        assert_eq!(view.frame(1).as_bytes(0).unwrap()[0], 46);
        assert_eq!(view.viewport(1), Some((160, 120)));
    }

    #[test]
    fn reject_late_missing_resized_or_incomplete_snapshots() {
        use std::{task::Poll, time::Duration};
        for scenario in 0..7 {
            let (mut pending, send) = queued();
            let mut frame = sample(45);
            if scenario == 0 {
                frame.pixels.pop();
            }
            if scenario == 1 {
                frame.size = mellow_host::Size::new(320, 240);
            }
            if scenario != 2 {
                send.send((scenario != 3).then_some(frame)).unwrap();
            }
            drop(send);
            let generation = match scenario {
                4 => None,
                5 => Some(6),
                _ => Some(5),
            };
            let now = pending.requested + Duration::from_secs(if scenario == 6 { 2 } else { 0 });
            assert!(
                matches!(pending.poll(generation, now), Poll::Ready(None)),
                "case {scenario}"
            );
        }
        let (pending, send) = queued();
        drop(pending);
        assert!(send.send(Some(sample(45))).is_err());
    }

    #[test]
    fn changing_the_reference_uses_the_captured_frames() {
        let mut pages = [pane(24), pane(21), pane(130)];
        let mut review = Inspection::capture(&pages, 1, false).unwrap();
        assert_eq!(review.counts(0), Some((0, 1)));
        assert_eq!(review.counts(1), None);
        assert_eq!(review.counts(2), Some((1, 1)));
        pages[0] = pane(21);
        pages[1].measurement.size = None;
        assert_eq!(review.viewport(1), Some((320, 434)));
        let mut releases = 0;
        review.mark(0, true, |_| releases += 1).unwrap();
        assert_eq!(releases, 2);
        assert_eq!(review.counts(0), None);
        assert_eq!(review.counts(1), Some((1, 1)));
        assert_eq!(review.frame(0).as_bytes(0).unwrap()[0], 24);
        assert_eq!(review.frame(1).as_bytes(0).unwrap()[0], 66);
        review.originals = true;
        assert_eq!(review.frame(1).as_bytes(0).unwrap()[0], 21);
        assert_eq!(review.frame(2).as_bytes(0).unwrap()[0], 130);
        assert!(review.mark(3, false, |_| panic!()).is_none());
        assert_eq!(review.reference(), 0);
        assert!(review.exact());
    }

    #[test]
    fn missing_private_or_outdated_images_prevent_inspection() {
        let mut pages = [pane(24), pane(21)];
        pages[0].shared = false;
        assert!(Inspection::capture(&pages, 1, false).is_none());
        pages[0].shared = true;
        pages[1].awaiting_frame = true;
        assert!(Inspection::capture(&pages, 1, false).is_none());
        pages[1].awaiting_frame = false;
        pages[0].image = None;
        assert!(Inspection::capture(&pages, 1, false).is_none());
    }
}
