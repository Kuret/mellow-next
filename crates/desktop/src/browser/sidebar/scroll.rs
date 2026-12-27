//! A narrow track outside the tab rows. Base the grip on the actual
//! viewport GPUI measured this frame, including after a font or DPI change.
use super::*;

struct Thumb {
    top: Pixels,
    length: Pixels,
    travel: Pixels,
    maximum: Pixels,
}

impl Thumb {
    fn new(height: Pixels, maximum: Pixels, offset: Pixels) -> Option<Self> {
        if maximum <= px(0.) || height <= px(32.) {
            return None;
        }
        let length = (height * (height / (height + maximum)))
            .max(px(28.))
            .min(height - px(2.));
        let travel = height - length;
        Some(Self {
            top: travel * (offset / maximum).clamp(0., 1.),
            length,
            travel,
            maximum,
        })
    }

    fn grab(&self, y: Pixels) -> Pixels {
        if (self.top..=self.top + self.length).contains(&y) {
            y - self.top
        } else {
            self.length * 0.5
        }
    }

    fn position(&self, y: Pixels, grab: Pixels) -> Pixels {
        self.maximum * ((y - grab) / self.travel).clamp(0., 1.)
    }
}

fn thumb(list: &ListState) -> Option<Thumb> {
    Thumb::new(
        list.viewport_bounds().size.height,
        list.max_offset_for_scrollbar().y,
        -list.scroll_px_offset_for_scrollbar().y,
    )
}

impl TabList {
    pub(in crate::browser) fn drag_thumb(&self, cursor: Pixels, grab: Pixels) {
        if let Some(thumb) = thumb(&self.state) {
            let y = cursor - self.state.viewport_bounds().top();
            self.state
                .set_offset_from_scrollbar(point(px(0.), -thumb.position(y, grab)));
        }
    }

    pub(in crate::browser) fn end_drag(&self) {
        self.state.scrollbar_drag_ended();
    }

    pub(super) fn scrollbar(&self, theme: Theme, cx: &mut Cx) -> Stateful<Div> {
        let state = self.state.clone();
        let last_width = self.last_width.clone();
        div()
            .id("tab-scrollbar")
            .absolute()
            .right(px(-5.))
            .w(px(7.))
            .h_full()
            .top_0()
            .child(
                canvas(
                    move |_, _, _| {
                        // GPUI 0.3 discards even explicit height hints when the list
                        // width changes, including on the very first layout. Restore
                        // them after the list prepaints and before reading extents.
                        let width = Some(state.viewport_bounds().size.width);
                        if last_width.replace(width) != width {
                            state.with_uniform_item_height(px(36.))
                        } else {
                            state
                        }
                    },
                    move |bounds, state, window, _| {
                        let Some(thumb) = thumb(&state) else { return };
                        let active = state.is_scrollbar_dragging()
                            || bounds.contains(&window.mouse_position());
                        let width = if active { px(5.) } else { px(3.) };
                        let grip = Bounds::new(
                            point(bounds.right() - width, bounds.top() + thumb.top),
                            size(width, thumb.length),
                        );
                        let tone = theme.sub.opacity(if active { 0.60 } else { 0.28 });
                        window.paint_quad(fill(grip, tone).corner_radii(width * 0.5));
                    },
                )
                .size_full(),
            )
            .hover(|style| style.cursor_default())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let list = &this.tab_list;
                    let Some(thumb) = thumb(&list.state) else {
                        return;
                    };
                    let y = event.position.y;
                    let grab = thumb.grab(y - list.state.viewport_bounds().top());
                    list.state.scrollbar_drag_started();
                    list.drag_thumb(y, grab);
                    this.resize = Some(Resize::Scrollbar(grab));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Thumb, px};

    #[test]
    fn drag_across_a_long_list_without_jumping_at_grab_time() {
        let max = px(360000.);
        let middle = Thumb::new(px(600.), max, max * 0.5).unwrap();
        assert_eq!(middle.length, px(28.));
        let y = middle.top + px(19.);
        let grab = middle.grab(y);
        assert_eq!(grab, px(19.));
        assert_eq!(middle.position(y, grab), max * 0.5);
        assert_eq!(middle.position(px(600.), grab), max);
        assert_eq!(middle.position(px(-1.), grab), px(0.));
        assert_eq!(middle.grab(px(60.)), px(14.));
        assert!(Thumb::new(px(600.), px(0.), px(0.)).is_none());
        assert!(Thumb::new(px(7.), max, px(0.)).is_none());
    }
}
