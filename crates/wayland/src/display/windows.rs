//! Route a GTK toplevel once, while it is still blank. A later title,
//! navigation or change in window creation order cannot transfer a route.
use super::*;
use crate::{
    Viewport,
    profile::{Channels, Layout},
};
use mellow_surface::{Surface, ViewId};
use smithay::wayland::{
    compositor::{get_parent, with_states},
    shell::xdg::XdgToplevelSurfaceData,
};

struct Window {
    top: ToplevelSurface,
    id: Option<ViewId>,
    viewport: Option<Viewport>,
    dirty: bool,
    /// The client waits for permission to draw its next frame.
    waiting: bool,
}

pub(super) struct Windows {
    namespace: String,
    surfaces: Vec<Window>,
    layout: Layout,
    changed: bool,
    focus: Option<WlSurface>,
    pointer: Option<ViewId>,
    buttons: Vec<u32>,
}

fn read_id(namespace: &str, title: &str) -> Option<ViewId> {
    let rest = title.strip_prefix(namespace)?.strip_prefix('-')?;
    let id = rest.parse::<ViewId>().ok()?;
    (rest == id.to_string()).then_some(id)
}

impl Windows {
    pub(super) fn add(&mut self, top: &ToplevelSurface) {
        self.surfaces.push(Window {
            top: top.clone(),
            id: None,
            viewport: None,
            dirty: true,
            waiting: true,
        });
        self.bind(top);
    }

    pub(super) fn remove(&mut self, top: &ToplevelSurface) {
        self.surfaces.retain(|w| w.top != *top);
        self.changed = true;
    }

    pub(super) fn bind(&mut self, top: &ToplevelSurface) {
        let Some(index) = self
            .surfaces
            .iter()
            .position(|w| &w.top == top && w.id.is_none())
        else {
            return;
        };
        let Some(id) = with_states(top.wl_surface(), |state| {
            let data = state
                .data_map
                .get::<XdgToplevelSurfaceData>()?
                .lock()
                .ok()?;
            read_id(&self.namespace, data.title.as_deref()?)
        }) else {
            return;
        };
        if self.surfaces.iter().any(|w| w.id == Some(id)) {
            return;
        }
        self.surfaces[index].id = Some(id);
        self.changed = true;
    }

    fn target(&self, id: ViewId) -> Option<WlSurface> {
        self.surfaces
            .iter()
            .find(|window| window.id == Some(id) && window.viewport.is_some_and(|v| !v.frozen))
            .map(|w| w.top.wl_surface().clone())
    }

    pub(super) fn extent(&self, top: &ToplevelSurface) -> Option<Size> {
        self.surfaces
            .iter()
            .find(|w| &w.top == top)?
            .viewport
            .map(|v| v.size)
    }

    pub(super) fn committed(&mut self, surface: &WlSurface, fresh: bool) {
        // A subsurface commit (such as a dropdown) damages its own page.
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(window) = self
            .surfaces
            .iter_mut()
            .find(|w| w.top.wl_surface() == &root)
        {
            window.dirty |= fresh;
            window.waiting = true;
        }
    }

    /// Give each visible client its next turn. A frozen page keeps waiting.
    pub(super) fn tick(&mut self, time: u32) {
        for window in &mut self.surfaces {
            if window.waiting && window.viewport.is_none_or(|v| !v.frozen) {
                window.waiting = false;
                Scene::presented(window.top.wl_surface(), time);
            }
        }
    }
}

impl Scene {
    pub(crate) fn share(&mut self, namespace: String) {
        self.windows = Some(Windows {
            namespace,
            surfaces: vec![],
            layout: Layout::new(),
            changed: false,
            focus: None,
            pointer: None,
            buttons: vec![],
        });
    }

    pub(crate) fn arrange(
        &mut self,
        channels: &Channels,
        time: u32,
    ) -> Option<std::sync::mpsc::SyncSender<()>> {
        let pending = std::mem::take(&mut *channels.pending.lock().unwrap());
        self.layout(pending.layout, time);
        for (id, event) in pending.events {
            self.send_view(id, event, time);
        }
        pending.flushed
    }

    fn layout(&mut self, layout: Option<Layout>, time: u32) {
        let Some(windows) = &mut self.windows else {
            return;
        };
        if let Some(layout) = layout {
            windows.layout = layout;
            windows.changed = true;
        }
        if !std::mem::take(&mut windows.changed) {
            return;
        }
        let mut focus = None;
        let mut changed = false;
        for window in &mut windows.surfaces {
            let next = window.id.and_then(|id| windows.layout.get(&id).copied());
            if let Some(viewport) = next {
                if viewport.focused && !viewport.frozen {
                    focus = Some(window.top.wl_surface().clone());
                }
                if window.viewport.is_none_or(|v| v.size != viewport.size) {
                    Self::configure_size(&window.top, viewport.size);
                }
            }
            if window.viewport != next {
                window.viewport = next;
                window.dirty = true;
                changed = true;
            }
        }
        let leave = windows
            .pointer
            .is_some_and(|id| windows.target(id).is_none());
        if focus != windows.focus {
            windows.focus = focus.clone();
            let keyboard = self.seat.get_keyboard().unwrap();
            // The new client would otherwise inherit held modifiers, or
            // receive a pressed key that was meant for the previous page.
            for code in keyboard.pressed_keys() {
                keyboard.input::<(), _>(
                    self,
                    code,
                    KeyState::Released,
                    SERIAL_COUNTER.next_serial(),
                    time,
                    |_, _, _| FilterResult::Forward,
                );
            }
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
        if changed {
            self.settle();
        }
        if leave {
            self.clear_pointer(time);
        }
    }

    fn clear_pointer(&mut self, time: u32) {
        let windows = self.windows.as_mut().unwrap();
        if windows.pointer.take().is_none() {
            return;
        }
        let buttons = std::mem::take(&mut windows.buttons);
        // An implicit grab lives until the last button is released. Move off
        // the page before releasing it, so cancellation is never a click.
        self.send_to(None, Input::Motion(-20., -20.), time);
        for button in buttons {
            self.send_to(None, Input::Button(button, false), time);
        }
    }

    fn send_view(&mut self, id: ViewId, input: Input, time: u32) {
        let windows = self.windows.as_mut().unwrap();
        let Some(root) = windows.target(id) else {
            return;
        };
        match input {
            Input::Motion(x, y) => {
                if !x.is_finite() || !y.is_finite() {
                    return;
                }
                if windows.pointer != Some(id) {
                    if x < 0. || y < 0. {
                        return;
                    }
                    self.clear_pointer(time);
                    self.windows.as_mut().unwrap().pointer = Some(id);
                }
            }
            Input::Button(button, down) => {
                if windows.pointer != Some(id) || !(0x110..=0x112).contains(&button) {
                    return;
                }
                if down {
                    if windows.buttons.contains(&button) {
                        return;
                    }
                    windows.buttons.push(button);
                } else if let Some(index) = windows.buttons.iter().position(|v| *v == button) {
                    windows.buttons.swap_remove(index);
                } else {
                    return;
                }
            }
            Input::Scroll(x, y) | Input::Wheel(x, y) => {
                if windows.pointer != Some(id) || !x.is_finite() || !y.is_finite() {
                    return;
                }
            }
            Input::Key(code, down) => {
                if code > 767
                    || windows.focus.as_ref() != Some(&root)
                    || self
                        .seat
                        .get_keyboard()
                        .unwrap()
                        .pressed_keys()
                        .contains(&(code + 8).into())
                        == down
                {
                    return;
                }
            }
            Input::Resize(_) => return,
        }
        self.send_to(Some(&root), input, time);
    }

    pub(crate) fn compose_windows(
        &mut self,
        renderer: &mut PixmanRenderer,
        channels: &Channels,
    ) -> Result<bool> {
        self.dirty = false;
        let mut changed = false;
        for window in &mut self.windows.as_mut().unwrap().surfaces {
            if !std::mem::take(&mut window.dirty) {
                continue;
            }
            // Initial chrome and the blank coordinator must never contribute
            // any pixels.
            let (Some(id), Some(viewport)) = (window.id, window.viewport) else {
                continue;
            };
            if viewport.frozen {
                continue;
            }
            let frame = if let Some(graphics) = &mut self.graphics {
                graphics
                    .compose(&window.top, viewport.size)?
                    .map(Surface::Texture)
            } else {
                Self::compose(&window.top, viewport.size, renderer)?.map(Surface::Pixels)
            };
            if let Some(frame) = frame {
                channels.frames.lock().unwrap().insert(id, frame);
                changed = true;
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_canonical_view_id_in_the_private_namespace_is_routable() {
        for value in [
            "random-13",
            "key-0",
            "key--1",
            "key-01",
            "key-+11",
            "key-4294967296",
            "key-3 (Tab)",
            "foo key-1",
        ] {
            assert_eq!(read_id("key", value), None);
        }
        assert_eq!(read_id("key", "key-13"), ViewId::new(13));
        assert_eq!(read_id("key", "key-4294967295"), Some(ViewId::MAX));
    }
}
