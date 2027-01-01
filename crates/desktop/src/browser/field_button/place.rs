//! Where the button goes for a field box. The page decides where its field
//! is, so the result never leaves the pane and never covers browser chrome.
use super::{FieldBox, Rect, rect};

const MIN_HEIGHT: f32 = 14.;
const MARGIN: f32 = 2.;
const GAP: f32 = 4.;

/// A resize reaches the engine a frame or two after the pane. Until the
/// two agree on the shape of the view, the box can't be trusted.
const SKEW: f32 = 0.05;

pub(super) fn button(pane: Rect, field: &FieldBox) -> Option<Rect> {
    if !field.valid() {
        return None;
    }
    let (left, top) = (f32::from(pane.left()), f32::from(pane.top()));
    let (wide, high) = (f32::from(pane.size.width), f32::from(pane.size.height));
    let sx = wide / field.view_width as f32;
    let sy = high / field.view_height as f32;
    if !(sx > 0. && sy > 0. && (sx / sy - 1.).abs() <= SKEW) {
        return None;
    }
    let (x, y) = (left + field.x as f32 * sx, top + field.y as f32 * sy);
    let (w, h) = (field.width as f32 * sx, field.height as f32 * sy);
    if h < MIN_HEIGHT {
        return None;
    }
    let side = (h - 8.).clamp(16., 24.);
    let inset = ((h - side) / 2.).clamp(MARGIN, 8.);
    // A narrow field keeps its whole width for text.
    let at = if w >= side * 4. {
        x + w - side - inset
    } else {
        x + w + GAP
    };
    let found = rect(at, y + (h - side) / 2., side, side);
    let fits = f32::from(found.left()) >= left + MARGIN
        && f32::from(found.top()) >= top + MARGIN
        && f32::from(found.right()) <= left + wide - MARGIN
        && f32::from(found.bottom()) <= top + high - MARGIN;
    fits.then_some(found)
}
