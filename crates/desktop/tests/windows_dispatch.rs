//! The Windows draw guard has no Win32 dependencies, so exercise its
//! nested message ordering even on a Linux build host.
#[path = "../../../vendor/gpui_platform_windows/src/draw_coordinator.rs"]
mod draw_coordinator;

use draw_coordinator::DrawCoordinator;
use std::{cell::Cell, rc::Rc};

#[test]
fn nested_task_messages_wake_once_after_the_outermost_draw() {
    let frames = Rc::new(DrawCoordinator::new());
    let wakes = Rc::new(Cell::new(0));
    for count in 0..3 {
        let guard = frames.try_begin_draw().unwrap();
        for _ in 0..4 {
            assert!(frames.try_begin_draw().is_none());
            let total = wakes.clone();
            let state = Rc::downgrade(&frames);
            frames.defer_wake(move || {
                assert!(!state.upgrade().unwrap().is_drawing());
                total.set(total.get() + 1);
            });
        }
        assert_eq!(wakes.get(), count);
        drop(guard);
        assert_eq!(wakes.get(), count + 1);
        drop(frames.try_begin_draw().unwrap());
        assert_eq!(wakes.get(), count + 1);
    }
}
