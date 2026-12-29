//! Resize a floating Linux window from the empty frame around the page.
use super::*;

fn edges(view: Size<Pixels>, tiled: Tiling) -> impl Iterator<Item = (ResizeEdge, Rect)> {
    use ResizeEdge::*;
    let (width, height) = (f32::from(view.width), f32::from(view.height));
    // Keep a strip for opening a compact sidebar on either edge. The corners
    // fill the outer inset, so a diagonal grab never lands on a live page.
    let rim = 4.;
    let c = layout::INSET;
    [
        (!tiled.left, Left, rect(0., 0., rim, height)),
        (!tiled.right, Right, rect(width - rim, 0., rim, height)),
        (!tiled.top, Top, rect(0., 0., width, rim)),
        (!tiled.bottom, Bottom, rect(0., height - rim, width, rim)),
        (!tiled.top && !tiled.left, TopLeft, rect(0., 0., c, c)),
        (
            !tiled.top && !tiled.right,
            TopRight,
            rect(width - c, 0., c, c),
        ),
        (
            !tiled.bottom && !tiled.left,
            BottomLeft,
            rect(0., height - c, c, c),
        ),
        (
            !tiled.bottom && !tiled.right,
            BottomRight,
            rect(width - c, height - c, c, c),
        ),
    ]
    .into_iter()
    .filter_map(|(free, edge, area)| free.then_some((edge, area)))
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    use ResizeEdge::*;
    match edge {
        Top | Bottom => CursorStyle::ResizeUpDown,
        Left | Right => CursorStyle::ResizeLeftRight,
        TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
        BottomLeft | TopRight => CursorStyle::ResizeUpRightDownLeft,
    }
}

impl Browser {
    pub(super) fn window_grips(
        &self,
        root: Stateful<Div>,
        w: &Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let Decorations::Client { tiling } = w.window_decorations() else {
            return root;
        };
        if self.full || w.is_maximized() {
            return root;
        }
        root.children(edges(w.viewport_size(), tiling).map(|(edge, area)| {
            div()
                .absolute()
                .left(area.left())
                .top(area.top())
                .w(area.size.width)
                .h(area.size.height)
                .occlude()
                .cursor(cursor(edge))
                .on_mouse_move(cx.listener(Self::motion))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    window.start_window_resize(edge);
                })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{ResizeEdge, Tiling, edges, point, px, size};
    use ResizeEdge::*;

    #[test]
    fn only_unconstrained_edges_can_resize() {
        let size = size(px(880.), px(750.));
        let tiling = Tiling {
            top: true,
            right: true,
            ..Default::default()
        };
        let enabled = edges(size, tiling).map(|(e, _)| e).collect::<Vec<_>>();
        assert_eq!(enabled, [Left, Bottom, BottomLeft]);
        assert_eq!(edges(size, Tiling::tiled()).count(), 0);
    }

    #[test]
    fn the_corners_win_within_the_inset() {
        let view = size(px(981.), px(656.));
        let edge = |x, y| {
            edges(view, Tiling::default())
                .filter_map(|(edge, area)| area.contains(&point(px(x), px(y))).then_some(edge))
                .last()
        };
        assert_eq!(edge(1., 1.), Some(TopLeft));
        assert_eq!(edge(980., 3.), Some(TopRight));
        assert_eq!(edge(2., 654.), Some(BottomLeft));
        assert_eq!(edge(975., 651.), Some(BottomRight));
        assert_eq!(edge(977., 150.), Some(Right));
        assert_eq!(edge(150., 1.), Some(Top));
        assert_eq!(edge(971., 220.), None);
        assert_eq!(edge(5., 381.), None);
    }
}
