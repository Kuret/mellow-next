//! The viewport is a local projection. Resizing the window never changes the
//! synchronized grid. Only releasing a divider issues a single shared command.
use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use mellow_session::{Layout, Region};
pub const INSET: f32 = 7.;
pub const GAP: f32 = 6.;
pub type Rect = Bounds<Pixels>;
pub type Pos = Point<Pixels>;

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Bounds::new(
        point(px(x.round()), px(y.round())),
        size(px(w.round().max(1.)), px(h.round().max(1.))),
    )
}
pub fn canvas(view: Size<Pixels>, sidebar: u16, right: bool, docked: bool, full: bool) -> Rect {
    let inset = if full { 0. } else { INSET };
    let side = if docked { sidebar as f32 } else { inset };
    let x = if right { inset } else { side };
    rect(
        x,
        inset,
        f32::from(view.width) - inset - side,
        f32::from(view.height) - inset * 2.,
    )
}
pub fn viewport(base: Rect, r: &Region) -> Rect {
    let w = f32::from(base.size.width) + GAP;
    let h = f32::from(base.size.height) + GAP;
    let x = (r.left * w).round();
    let y = (r.top * h).round();
    rect(
        f32::from(base.left()) + x,
        f32::from(base.top()) + y,
        ((r.left + r.width) * w).round() - x - GAP,
        ((r.top + r.height) * h).round() - y - GAP,
    )
}
pub fn grip(base: Rect, r: &Region) -> Rect {
    let b = viewport(base, r);
    let p = f32::from(r.first_percent) / 100.;
    if r.vertical {
        rect(
            b.left().into(),
            f32::from(b.top()) + (f32::from(b.size.height) + GAP) * p - GAP,
            b.size.width.into(),
            GAP,
        )
    } else {
        rect(
            f32::from(b.left()) + (f32::from(b.size.width) + GAP) * p - GAP,
            b.top().into(),
            GAP,
            b.size.height.into(),
        )
    }
}
pub fn percent(base: Rect, r: &Region, at: Pos) -> u8 {
    let b = viewport(base, r);
    let (a, t) = if r.vertical {
        (at.y - b.top(), b.size.height)
    } else {
        (at.x - b.left(), b.size.width)
    };
    ((100. * (f32::from(a) + GAP / 2.) / (f32::from(t) + GAP)).round() as u8).clamp(10, 90)
}

pub fn preview(layout: &mut Layout, id: &str, percent: u8) {
    let Some(divider) = layout.dividers.iter_mut().find(|r| r.id == id) else {
        return;
    };
    let r = divider.clone();
    divider.first_percent = percent;
    let (start, width) = if r.vertical {
        (r.top, r.height)
    } else {
        (r.left, r.width)
    };
    let from = start + width * f32::from(r.first_percent) / 100.;
    let to = start + width * f32::from(percent) / 100.;
    let end = start + width;
    let map = |a: f32| {
        if a <= from {
            start + (a - start) * (to - start) / (from - start)
        } else {
            to + (a - from) * (end - to) / (end - from)
        }
    };
    for child in layout.panes.iter_mut().chain(&mut layout.dividers) {
        let epsilon = 1e-5;
        if child.id == id
            || child.top < r.top - epsilon
            || child.left < r.left - epsilon
            || child.top + child.height > r.top + r.height + epsilon
            || child.left + child.width > r.left + r.width + epsilon
        {
            continue;
        }
        if r.vertical {
            let end = map(child.top + child.height);
            child.top = map(child.top);
            child.height = end - child.top;
        } else {
            let end = map(child.left + child.width);
            child.left = map(child.left);
            child.width = end - child.left;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_session::Session;
    #[test]
    fn sidebar_side_and_compact_mode_use_window_height() {
        let view = size(px(1090.), px(743.));
        assert_eq!(
            canvas(view, 235, false, true, false),
            rect(235., 7., 848., 729.)
        );
        assert_eq!(
            canvas(view, 235, true, true, false),
            rect(7., 7., 848., 729.)
        );
        assert_eq!(
            canvas(view, 235, true, false, false),
            rect(7., 7., 1076., 729.)
        );
        assert_eq!(
            canvas(view, 235, false, false, true),
            rect(0., 0., 1090., 743.)
        );
    }
    #[test]
    fn dragging_a_parent_preserves_nested_ratios_and_seams() {
        let d = tempfile::tempdir().unwrap();
        let core = Session::desktop(d.path(), None).unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|s| {
            core.open_url(String::new(), format!("https://{s}.example/"))
                .unwrap()
                .id
        });
        core.split_tabs(a.clone(), b, false).unwrap();
        core.split_tabs(a.clone(), c, true).unwrap();
        let original = core.layout(a.clone()).unwrap();
        let mut layout = original.clone();
        let area = rect(211., 7., 903., 707.);
        preview(&mut layout, &original.dividers[0].id, 68);
        let [left, below, right] = [0, 1, 2].map(|i| viewport(area, &layout.panes[i]));
        let across = grip(area, &layout.dividers[0]);
        let down = grip(area, &layout.dividers[1]);
        assert_eq!(left.size.width, below.size.width);
        assert_eq!(below.top(), down.bottom());
        assert_eq!(left.bottom(), down.top());
        assert_eq!(right.left(), across.right());
        assert_eq!(below.right(), across.left());
        assert_eq!(right.right(), area.right());
        assert_eq!(below.bottom(), area.bottom());
        assert_eq!(percent(area, &layout.dividers[0], across.center()), 68);
        assert_eq!(core.layout(a).unwrap().dividers[0].first_percent, 50);
    }
}
