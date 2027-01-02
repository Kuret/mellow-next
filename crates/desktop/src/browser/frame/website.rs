use super::*;

fn matches_hit(bounds: Rect, press: Pos, hit: (u16, u16)) -> bool {
    let point = bounds.origin
        + point(
            bounds.size.width * (f32::from(hit.0) / 10000.),
            bounds.size.height * (f32::from(hit.1) / 10000.),
        );
    bounds.contains(&press) && hit.1 <= 2000 && (press - point).magnitude() <= 3.
}

impl Browser {
    pub(super) fn move_from_website(
        &mut self,
        e: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some((id, WebButton::Left, Some(press))) = &self.mouse_page else {
            return false;
        };
        if !e.dragging()
            || keys::flags(e.modifiers) != 0
            || self.full
            || w.is_fullscreen()
            || !w.is_window_active()
            || self.menu.is_some()
            || self.editing.is_some()
            || self.preview.is_some()
            || self.presenting()
            || *id != self.active
            || cx.has_active_drag()
        {
            if let Some((_, _, candidate)) = &mut self.mouse_page {
                *candidate = None;
            }
            return false;
        }
        let Some(page) = self.pages.get_mut(id) else {
            return false;
        };
        // Cursor, hover and selection events follow the moving pointer.
        // The renderer checked the exact target at mouse-down instead.
        if !page.visible
            || !page
                .window_grip
                .is_some_and(|hit| matches_hit(page.bounds, *press, hit))
            || (*press - e.position).magnitude() < if w.is_maximized() { 50. } else { 4. }
        {
            return false;
        }
        // A system move consumes the physical release. Release outside the page
        // before handing off so the renderer can't keep selecting or click a link.
        page.window_grip = None;
        page.input(Input::Motion(-1., -1.));
        page.action(Web::Click {
            button: WebButton::Left,
            down: false,
            count: 1,
            modifiers: 0,
        });
        page.action(Web::Leave);
        self.mouse_page = None;
        move_window(w);
        cx.stop_propagation();
        true
    }
}

#[cfg(not(windows))]
fn move_window(w: &Window) {
    w.start_window_move()
}

// GPUI's Windows backend has no start_window_move implementation. Post to
// the system menu instead of nesting a modal move loop inside a GPUI event.
#[cfg(windows)]
fn move_window(w: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::ReleaseCapture,
        WindowsAndMessaging::{HTCAPTION, PostMessageW, SC_MOVE, WM_SYSCOMMAND},
    };
    if let Ok(handle) = HasWindowHandle::window_handle(w)
        && let RawWindowHandle::Win32(window) = handle.as_raw()
    {
        // SAFETY: this is the current top-level HWND. No pointers are posted.
        unsafe {
            ReleaseCapture();
            PostMessageW(
                window.hwnd.get() as _,
                WM_SYSCOMMAND,
                (SC_MOVE | HTCAPTION) as usize,
                0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{matches_hit, point, px, rect};
    #[test]
    fn only_a_matching_hit_in_this_panes_header_can_move_the_window() {
        let b = rect(240., 24., 1000., 500.);
        let start = point(px(440.), px(59.));
        assert!(matches_hit(b, start, (2000, 700)));
        assert!(!matches_hit(b, start, (4400, 700)));
        assert!(matches_hit(b, point(px(440.), px(85.)), (2000, 1220)));
        assert!(!matches_hit(b, point(px(440.), px(125.)), (2000, 2020)));
    }
}
