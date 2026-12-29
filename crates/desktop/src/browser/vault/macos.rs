//! Listen on the workspace center, which owns the system power and user
//! session notifications. Display sleep need not put the machine to sleep.
use block2::RcBlock;
use gpui::BackgroundExecutor;
use objc2::{
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceScreensDidWakeNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillPowerOffNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter};
use std::ptr::NonNull;

pub(super) struct Listener {
    center: Retained<NSNotificationCenter>,
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

pub(super) fn listen(_: &BackgroundExecutor, lock: impl Fn() + Send + Sync + 'static) -> Listener {
    register(NSWorkspace::sharedWorkspace().notificationCenter(), lock)
}

fn register(
    center: Retained<NSNotificationCenter>,
    lock: impl Fn() + Send + Sync + 'static,
) -> Listener {
    let callback = RcBlock::new(move |_: NonNull<NSNotification>| lock());
    // SAFETY: AppKit provides these constant names. The block owns only
    // thread-safe state, uses no UI objects and ignores the notification.
    // None binds no sender or delivery queue.
    let observers = unsafe {
        [
            NSWorkspaceSessionDidResignActiveNotification,
            NSWorkspaceScreensDidSleepNotification,
            NSWorkspaceWillSleepNotification,
            NSWorkspaceWillPowerOffNotification,
            NSWorkspaceDidWakeNotification,
            NSWorkspaceScreensDidWakeNotification,
        ]
        .into_iter()
        .map(|name| {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &callback)
        })
        .collect()
    };
    Listener { center, observers }
}

impl Drop for Listener {
    fn drop(&mut self) {
        for token in &self.observers {
            // SAFETY: this is the same center that created and retained the token.
            unsafe { self.center.removeObserver((**token).as_ref()) };
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn only_a_live_listener_handles_the_private_workspace_events() {
        let center = NSNotificationCenter::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let hits = calls.clone();
        let listener = register(center.clone(), move || {
            hits.fetch_add(1, Ordering::SeqCst);
        });
        // SAFETY: this test-owned center never posts into the user's
        // workspace. No object is required by these observers.
        let post = || unsafe {
            for name in [
                NSWorkspaceWillSleepNotification,
                NSWorkspaceDidWakeNotification,
                NSWorkspaceSessionDidResignActiveNotification,
                NSWorkspaceScreensDidSleepNotification,
                NSWorkspaceScreensDidWakeNotification,
                NSWorkspaceWillPowerOffNotification,
            ] {
                center.postNotificationName_object(name, None);
            }
        };
        post();
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        drop(listener);
        post();
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }
}
