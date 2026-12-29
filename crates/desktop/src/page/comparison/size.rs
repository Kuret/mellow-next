//! Keep the viewport used for layout separate from the on-screen destination.
//! A fixed comparison uses one image pixel per logical pixel at 100% zoom.
//! Resizing or moving the window only changes the destination rectangle.
use super::{Rect, Size, label, rect, viewport};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageSize(Option<Size>);

const PRESETS: &[(u16, u16)] = &[
    (390, 844),
    (844, 390),
    (768, 1024),
    (1280, 800),
    (1440, 900),
];

impl PageSize {
    pub fn fixed(width: u16, height: u16) -> Option<Self> {
        // Keep even the largest four-way capture within the existing
        // per-frame limits. A narrow, tall viewport is valid too.
        if !(160..=1920).contains(&width)
            || !(120..=1920).contains(&height)
            || u32::from(width) * u32::from(height) > 1920 * 1200
        {
            return None;
        }
        Some(Self(Some(Size::new(width.into(), height.into()))))
    }

    pub fn dimensions(self) -> Option<(u32, u32)> {
        self.0.map(|size| (size.width(), size.height()))
    }

    pub fn cycle(self, direction: i8) -> Self {
        let current = PRESETS
            .iter()
            .position(|&(w, h)| self.dimensions() == Some((w.into(), h.into())));
        let next = match direction.signum() {
            1 => current.map_or(0, |i| i + 1),
            -1 => match current.unwrap_or(PRESETS.len()).checked_sub(1) {
                Some(index) => index,
                None => return Self::default(),
            },
            _ => return Self::default(),
        };
        PRESETS
            .get(next)
            .and_then(|&(w, h)| Self::fixed(w, h))
            .unwrap_or_default()
    }

    pub(super) fn layout(self, cell: Rect, scale: f32) -> (Rect, Option<Rect>, Size) {
        let (area, caption) = label(cell);
        let Some(size) = self.0 else {
            return (area, caption, viewport(area).scaled(scale));
        };
        let w = f32::from(area.size.width);
        let h = f32::from(area.size.height);
        let fit = (w / size.width() as f32)
            .min(h / size.height() as f32)
            .min(1.);
        let width = (size.width() as f32 * fit).round().max(1.);
        let height = (size.height() as f32 * fit).round().max(1.);
        let view = rect(
            f32::from(area.left()) + ((w - width) * 0.5).floor(),
            f32::from(area.top()) + ((h - height) * 0.5).floor(),
            width,
            height,
        );
        (view, caption, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::comparison::{Pane, split};
    use gpui::{point, px};

    #[test]
    fn only_explicit_bounded_frames_can_override_the_monitor_scale() {
        for (width, height) in [
            (0, 0),
            (159, 120),
            (160, 119),
            (1921, 300),
            (600, 1921),
            (1920, 1201),
            (u16::MAX, u16::MAX),
        ] {
            assert!(PageSize::fixed(width, height).is_none());
        }
        let cell = rect(11., 15., 400., 886.);
        let (base, caption, scaled) = PageSize::default().layout(cell, 1.5);
        assert_eq!(base, rect(11., 15., 400., 860.));
        assert_eq!(scaled, Size::new(400, 860).scaled(1.5));
        let frame = PageSize::fixed(390, 844).unwrap();
        let (phone, label, physical) = frame.layout(cell, 1.5);
        assert_eq!(phone, rect(16., 23., 390., 844.));
        assert_eq!(label, caption);
        assert_eq!(physical, Size::new(390, 844));
        assert_eq!(frame.layout(cell, 2.), frame.layout(cell, 1.));
    }

    #[test]
    fn full_size_target_remains_inside_every_grid_cell() {
        for n in 2..=4 {
            for (w, h) in [(420., 700.), (825., 450.), (1300., 880.), (2100., 1300.)] {
                for &(width, height) in PRESETS {
                    let preset = PageSize::fixed(width, height).unwrap();
                    for i in 0..n {
                        let cell = split(rect(220., 7., w, h), i, n);
                        let (view, label, size) = preset.layout(cell, 1.5);
                        assert_eq!(size, Size::new(width.into(), height.into()));
                        assert!(view.left() >= cell.left() && view.right() <= cell.right());
                        assert!(
                            view.top() >= cell.top()
                                && view.bottom() <= label.map_or(cell.bottom(), |r| r.top())
                        );
                        assert!(
                            (f32::from(view.size.height) / f32::from(height)
                                - f32::from(view.size.width) / f32::from(width))
                            .abs()
                                < 0.003
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn shrink_to_fit_keeps_hits_relative_to_the_image_and_bars_outside() {
        let cell = rect(214., 12., 400., 448.);
        let mut pane = Pane::new(
            "Test",
            "",
            cell,
            2.,
            false,
            PageSize::fixed(390, 844).unwrap(),
        );
        assert_eq!(pane.bounds, rect(316., 12., 195., 422.));
        assert!(pane.point(point(px(300.), px(90.))).is_none());
        assert!(pane.point(point(px(400.), px(438.))).is_none());
        let target = pane.point(point(px(413.5), px(223.))).unwrap();
        let (x, y) = target.pixels(390., 844.);
        assert!((x - 195.).abs() < 0.1 && (y - 422.).abs() < 0.1);
        pane.resize(Size::new(1280, 800));
        assert!(pane.awaiting_frame);
    }

    #[test]
    fn preset_order_includes_fit_in_both_directions() {
        let fit = PageSize::default();
        let mut next = fit;
        for &(w, h) in PRESETS {
            let previous = next;
            next = next.cycle(1);
            assert_eq!(next, PageSize::fixed(w, h).unwrap());
            assert_eq!(next.cycle(-1), previous);
            assert_eq!(next.cycle(0), fit);
        }
        assert_eq!(next.cycle(1), fit);
        assert_eq!(fit.cycle(-1), next);
    }
}
