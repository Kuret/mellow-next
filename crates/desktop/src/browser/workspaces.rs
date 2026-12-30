//! The footer represents one window. An open partition is a local choice,
//! even if it has no selected tab or is waiting for its content to sync.
use super::*;

pub(super) fn symbol(item: &SpaceChoice, index: usize) -> &'static str {
    match item.kind {
        SpaceKind::Protected => "lock",
        SpaceKind::Isolated => "box",
        SpaceKind::Ordinary => space_icon(&item.label, index),
    }
}

/// Reserve room for the other controls, including Lock in a separate Space.
/// Each 26 px button needs a 2 px gap.
pub(super) fn icon_window(
    count: usize,
    index: usize,
    width: u16,
    isolated: bool,
) -> std::ops::Range<usize> {
    let room = usize::from(width).saturating_sub(if isolated { 137 } else { 107 });
    let capacity = (room / 28).clamp(2, 7).min(count);
    let start = index.saturating_sub(capacity / 2).min(count - capacity);
    start..start + capacity
}

#[derive(Default)]
pub(super) struct Swipe {
    last: Option<Instant>,
    distance: f32,
    moved: bool,
}

impl Swipe {
    fn push(&mut self, now: Instant, delta: f32, wheel: bool) -> Option<bool> {
        if self
            .last
            .is_none_or(|t| now.duration_since(t) > Duration::from_millis(170))
        {
            self.distance = 0.;
            self.moved = false;
        }
        self.last = Some(now);
        self.distance += delta;
        if delta == 0. || !wheel && (self.moved || self.distance.abs() < 36.) {
            return None;
        }
        self.moved = true;
        Some(if wheel {
            delta > 0.
        } else {
            self.distance > 0.
        })
    }
}

impl Browser {
    pub(super) fn open_spaces(&self) -> Vec<SpaceChoice> {
        let Some(root) = self.ordinary_core() else {
            return vec![];
        };
        let open = self
            .parked
            .keys()
            .flatten()
            .cloned()
            .chain(self.core.partition_id())
            .collect();
        root.open_spaces(open)
    }

    pub(super) fn is_current_space(&self, choice: &SpaceChoice) -> bool {
        match self.core.partition_id() {
            Some(id) => choice.kind != SpaceKind::Ordinary && id == choice.id,
            None => choice.kind == SpaceKind::Ordinary && self.sidebar.space_id == choice.id,
        }
    }

    pub(super) fn choose_space(&mut self, choice: SpaceChoice, cx: &mut Cx) {
        if self.preview.is_some()
            || self.importing
            || self.transfer.is_some()
            || !self
                .open_spaces()
                .iter()
                .any(|s| s.kind == choice.kind && s.id == choice.id)
        {
            return;
        }
        self.dismiss();
        if self.is_current_space(&choice) {
            return;
        }
        if choice.kind == SpaceKind::Ordinary {
            self.return_to_main(cx);
            if self.sidebar.space_id != choice.id {
                self.switch_space(choice.id, cx);
            }
        } else {
            self.enter_open_partition(&choice.id, isolated::Entry::Select, cx);
        }
    }

    pub(super) fn step_space(&mut self, previous: bool, w: &mut Window, cx: &mut Cx) {
        let row = self.open_spaces();
        let Some(i) = row.iter().position(|s| self.is_current_space(s)) else {
            return;
        };
        let index = if previous { i + row.len() - 1 } else { i + 1 };
        self.run(Op::Space(row[index % row.len()].clone()), w, cx);
    }

    pub(super) fn scroll_spaces(
        &mut self,
        event: &ScrollEvent,
        footer: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.editing.is_some()
            || self.menu.is_some()
            || self.resize.is_some()
            || self.preview.is_some()
            || self.gate.is_some()
            || self.sidebar.locked
        {
            return;
        }
        let delta = event.delta.pixel_delta(px(40.));
        let axis = if delta.x.abs() > delta.y.abs() {
            delta.x
        } else if footer {
            delta.y
        } else {
            return;
        };
        let wheel = matches!(event.delta, ScrollDelta::Lines(_));
        if let Some(previous) = self.space_swipe.push(Instant::now(), axis.into(), wheel) {
            self.step_space(previous, w, cx);
        }
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Swipe, icon_window};
    #[test]
    fn one_switch_per_trackpad_gesture_but_each_wheel_notch_counts() {
        let now = Instant::now();
        let mut swipe = Swipe::default();
        assert_eq!(swipe.push(now, -15., false), None);
        assert_eq!(swipe.push(now, -25., false), Some(false));
        assert_eq!(swipe.push(now, -75., false), None);
        let later = now + Duration::from_millis(250);
        assert_eq!(swipe.push(later, 50., false), Some(true));
        assert_eq!(swipe.push(later, -40., true), Some(false));
        assert_eq!(swipe.push(later, -40., true), Some(false));
    }

    #[test]
    fn footer_icon_window_keeps_the_active_space_visible() {
        for (width, isolated, slots) in [
            (210, false, 3),
            (210, true, 2),
            (232, false, 4),
            (232, true, 3),
            (400, true, 7),
        ] {
            assert_eq!(icon_window(0, 0, width, isolated), 0..0);
            for count in [1, 2, 14, 78] {
                for index in 0..count {
                    let window = icon_window(count, index, width, isolated);
                    assert!(window.contains(&index));
                    assert_eq!(window.len(), count.min(slots));
                    assert!(window.end <= count);
                }
            }
        }
        // Lock returns to the ordinary Space at the other end of the strip.
        assert_eq!(icon_window(14, 13, 210, true), 12..14);
        assert_eq!(icon_window(13, 0, 210, false), 0..3);
    }
}
