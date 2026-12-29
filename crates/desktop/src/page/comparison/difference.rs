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
            .map(|pane| {
                if !pane.ready() {
                    return None;
                }
                Some(Still {
                    frame: pane.image.clone()?,
                    viewport: pane.css_viewport(),
                    highlight: None,
                })
            })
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

    pub fn can_inspect(&self) -> bool {
        self.inspection.is_none()
            && self.pressed.is_none()
            && self.replay.settled()
            && self.panes.iter().all(|p| p.ready() && p.image.is_some())
    }

    pub fn inspect(&mut self, exact: bool) -> bool {
        if !self.can_inspect() {
            return false;
        }
        let Some(snapshot) = Inspection::capture(&self.panes, self.leader(), exact) else {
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
        let mut pane = Pane::new("Test", "", rect(0., 0., 320., 460.), 1., false);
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
