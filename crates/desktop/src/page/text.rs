//! Geometry and identity for the local OS text service. No field contents,
//! selection text or document offsets are required from a renderer.
use crate::layout::{Pos, Rect, rect};
use mellow_host::WebAction;
use std::cell::Cell;
use std::sync::{Arc, Weak};

#[derive(Default)]
pub struct TextFocus {
    session: Arc<()>,
    glyph: Option<(u32, u32, u32)>,
    held: Cell<[u64; 4]>,
}

impl TextFocus {
    pub fn session(&self) -> Weak<()> {
        Arc::downgrade(&self.session)
    }

    pub(super) fn reset(&mut self) {
        self.glyph = None;
        self.held.set([0; 4]);
        if Arc::weak_count(&self.session) != 0 {
            self.session = Arc::new(());
        }
    }

    // A shell shortcut or another tab can consume the press. Match
    // releases to this view's keys without retaining any typed text.
    pub(super) fn accepts(&self, action: &WebAction) -> bool {
        let WebAction::Key { code, down, .. } = action else {
            return true;
        };
        let mut held = self.held.get();
        let Some(word) = held.get_mut(usize::from(*code) / 64) else {
            return false;
        };
        let bit = 1u64 << (*code % 64);
        if *down {
            *word |= bit;
        } else if *word & bit != 0 {
            *word &= !bit;
        } else {
            return false;
        }
        self.held.set(held);
        true
    }

    pub(super) fn place(&mut self, x: u32, y: u32, height: u32) {
        self.glyph = Some((x, y, height));
    }

    /// The OS can request placement before the renderer answers. Keep
    /// that initial rectangle inside this pane, near the pointer if possible.
    pub fn anchor(&self, area: Rect, pointer: Pos) -> Rect {
        let w = f32::from(area.size.width).max(1.);
        let h = f32::from(area.size.height).max(1.);
        let local = pointer - area.origin;
        let (x, y, height) = match self.glyph {
            Some((x, y, height)) => (x as f32, y as f32, height as f32),
            None if area.contains(&pointer) => (f32::from(local.x), f32::from(local.y), 16.),
            None => (0., 0., 16.),
        };
        let height = height.clamp(1., h);
        rect(
            f32::from(area.left()) + x.clamp(0., w - 1.),
            f32::from(area.top()) + y.clamp(0., h - height),
            1.,
            height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    #[test]
    fn new_focus_cannot_reuse_a_pending_composition() {
        let mut focus = TextFocus::default();
        let other_tab = TextFocus::default();
        let old = focus.session();
        assert!(!old.ptr_eq(&other_tab.session()));
        focus.reset();
        assert!(!old.ptr_eq(&focus.session()));
        assert!(old.upgrade().is_none());
    }

    #[test]
    fn only_a_matching_key_press_in_this_focus_can_release() {
        let mut page = TextFocus::default();
        let other = TextFocus::default();
        let key = |code, down| WebAction::Key {
            code,
            down,
            modifiers: 0,
            text: String::new(),
        };
        // Finder consumed Return. Holding a page key produces repeats,
        // followed by exactly one release.
        assert!(!page.accepts(&key(13, false)));
        for code in [0, 13, 65, 127, 128, 222, 255] {
            assert!(page.accepts(&key(code, true)));
            assert!(page.accepts(&key(code, true)));
            assert!(!other.accepts(&key(code, false)));
        }
        for code in [0, 65, 127, 128, 222, 255] {
            assert!(page.accepts(&key(code, false)));
            assert!(!page.accepts(&key(code, false)));
        }
        page.reset();
        assert!(!page.accepts(&key(13, false)));
        assert!(!page.accepts(&key(256, true)));
    }

    #[test]
    fn candidate_bounds_cannot_cover_another_pane() {
        let mut focus = TextFocus::default();
        let pane = rect(500., 100., 320., 120.);
        let mouse = point(px(30.), px(40.));
        assert_eq!(focus.anchor(pane, mouse), rect(500., 100., 1., 16.));
        focus.place(16, 20, 19);
        assert_eq!(focus.anchor(pane, mouse), rect(516., 120., 1., 19.));
        focus.place(4000, 900, 200);
        assert_eq!(focus.anchor(pane, mouse), rect(819., 100., 1., 120.));
        focus.reset();
        assert_eq!(
            focus.anchor(pane, point(px(640.), px(180.))),
            rect(640., 180., 1., 16.)
        );
    }
}
