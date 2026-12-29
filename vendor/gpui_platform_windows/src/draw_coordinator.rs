// Mellow Next modification to GPUI's Windows draw coordinator.
use std::cell::Cell;

/// Shared by all windows on the UI thread. A graphics driver can pump Win32
/// messages during Present, while GPUI still holds the app's mutable borrow.
/// Neither another draw nor a queued app task can run during that interval.
pub(crate) struct DrawCoordinator {
    drawing: Cell<bool>,
    wake: Cell<Option<Box<dyn FnOnce()>>>,
}

impl DrawCoordinator {
    pub(crate) fn new() -> Self {
        Self {
            drawing: Cell::new(false),
            wake: Cell::new(None),
        }
    }

    pub(crate) fn is_drawing(&self) -> bool {
        self.drawing.get()
    }

    pub(crate) fn try_begin_draw(&self) -> Option<DrawWindowGuard<'_>> {
        if self.drawing.replace(true) {
            None
        } else {
            Some(DrawWindowGuard { coordinator: self })
        }
    }

    /// The runnables stay in their original priority queues. Defer only
    /// the wake-up message, coalescing duplicates until the draw ends.
    pub(crate) fn defer_wake(&self, wake: impl FnOnce() + 'static) {
        debug_assert!(self.is_drawing());
        self.wake.set(Some(Box::new(wake)));
    }
}

pub(crate) struct DrawWindowGuard<'a> {
    coordinator: &'a DrawCoordinator,
}

impl Drop for DrawWindowGuard<'_> {
    fn drop(&mut self) {
        self.coordinator.drawing.set(false);
        if let Some(wake) = self.coordinator.wake.take() {
            wake();
        }
    }
}
