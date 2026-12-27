//! Route a GTK toplevel once, while it is still blank. A later title,
//! navigation or change in window creation order cannot transfer a route.
use super::*;
use crate::{
    Viewport,
    profile::{Channels, Layout},
};
use mellow_surface::ViewId;
use smithay::wayland::{
    compositor::{get_parent, with_states},
    shell::xdg::XdgToplevelSurfaceData,
};

struct Window {
    top: ToplevelSurface,
    id: Option<ViewId>,
    viewport: Option<Viewport>,
    dirty: bool,
}

pub(super) struct Windows {
    namespace: String,
    surfaces: Vec<Window>,
    layout: Layout,
    changed: bool,
    focus: Option<WlSurface>,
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

    pub(super) fn extent(&self, top: &ToplevelSurface) -> Option<Size> {
        self.surfaces
            .iter()
            .find(|w| &w.top == top)?
            .viewport
            .map(|v| v.size)
    }

    pub(super) fn committed(&mut self, surface: &WlSurface) {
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
            window.dirty = true;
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
        });
    }

    pub(crate) fn arrange(&mut self, channels: &Channels) {
        let Some(windows) = &mut self.windows else {
            return;
        };
        if let Some(layout) = channels.layout.lock().unwrap().take() {
            windows.layout = layout;
            windows.changed = true;
        }
        if !std::mem::take(&mut windows.changed) {
            return;
        }
        let mut focus = None;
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
                self.dirty = true;
            }
        }
        if focus != windows.focus {
            windows.focus = focus.clone();
            self.seat
                .get_keyboard()
                .unwrap()
                .set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
    }

    pub(crate) fn compose_windows(
        &mut self,
        renderer: &mut PixmanRenderer,
        time: u32,
        channels: &Channels,
    ) -> Result<bool> {
        self.dirty = false;
        let mut changed = false;
        for window in &mut self.windows.as_mut().unwrap().surfaces {
            if !std::mem::take(&mut window.dirty) {
                continue;
            }
            let (Some(id), Some(viewport)) = (window.id, window.viewport) else {
                // Initial chrome and the blank coordinator also have to
                // finish GTK startup, but must never contribute any pixels.
                Self::presented(window.top.wl_surface(), time);
                continue;
            };
            if !viewport.frozen
                && let Some(frame) = Self::compose(&window.top, viewport.size, renderer, time)?
            {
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
