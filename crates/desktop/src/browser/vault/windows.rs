use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::RemoteDesktop::{
        NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

use super::super::{Browser, Cx};
use std::sync::atomic::{AtomicU64, Ordering};

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Register once per top-level window. Display affinity can be turned off
/// after the first ordinary frame, without dropping session notifications.
#[derive(Default)]
pub(in super::super) struct Shield {
    registered: bool,
    masked: bool,
    release: bool,
    seen: u64,
    #[cfg(test)]
    pub(in super::super) simulate_affinity: bool,
}

impl Shield {
    fn apply(&mut self, w: &Window, active: bool) -> bool {
        if !active && !self.masked {
            return true;
        }
        let handle = match HasWindowHandle::window_handle(w) {
            Ok(handle) => handle,
            // GPUI's test window has no HWND. Only simulate protection when
            // the test asks for it, so the failure path stays testable too.
            #[cfg(test)]
            Err(raw_window_handle::HandleError::NotSupported) if self.simulate_affinity => {
                self.masked = active;
                return true;
            }
            Err(_) => return false,
        };
        let RawWindowHandle::Win32(win) = handle.as_raw() else {
            return false;
        };
        let hwnd = win.hwnd.get() as HWND;
        // SAFETY: GPUI owns a live HWND on its GUI thread. The subclass
        // has no application pointers and unregisters on WM_NCDESTROY.
        unsafe {
            if !self.registered {
                self.seen = GENERATION.load(Ordering::Acquire);
                if SetWindowSubclass(hwnd, Some(events), 0x4d4c, 0) == 0 {
                    return false;
                }
                if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0 {
                    RemoveWindowSubclass(hwnd, Some(events), 0x4d4c);
                    return false;
                }
                self.registered = true;
            }
            if self.masked != active {
                let mode = if active {
                    WDA_EXCLUDEFROMCAPTURE
                } else {
                    WDA_NONE
                };
                if SetWindowDisplayAffinity(hwnd, mode) == 0 {
                    return false;
                }
                self.masked = active;
            }
        }
        true
    }
}

impl Browser {
    pub(in super::super) fn check_windows_lock(&mut self, cx: &mut Cx) {
        let n = GENERATION.load(Ordering::Acquire);
        if self.shield.registered && n != self.shield.seen {
            self.shield.seen = n;
            self.lock_session(cx);
        }
    }

    pub(in super::super) fn sync_windows_capture(&mut self, w: &mut Window, cx: &mut Cx) {
        self.check_windows_lock(cx);
        if self.core.is_protected() || self.gate.as_ref().is_some_and(|gate| gate.link.is_none()) {
            self.shield.release = false;
            if !self.shield.apply(w, true) {
                self.release_gate(cx);
                if self.core.is_protected() {
                    self.close_partition(cx);
                }
                self.tell("Windows couldn’t protect this window from screen capture.");
                cx.notify();
            }
        } else if self.shield.masked {
            if self.shield.release {
                let _ = self.shield.apply(w, false);
            } else {
                self.shield.release = true;
                cx.notify();
            }
        }
    }
}

unsafe extern "system" fn events(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    let event = wparam as u32;
    let conceal = match message {
        WM_WTSSESSION_CHANGE => matches!(
            event,
            WTS_SESSION_LOCK | WTS_REMOTE_DISCONNECT | WTS_CONSOLE_DISCONNECT | WTS_SESSION_LOGOFF
        ),
        WM_POWERBROADCAST => matches!(event, PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC),
        WM_SIZE => event == SIZE_MINIMIZED,
        _ => false,
    };
    // SAFETY: comctl32 supplies this window's handle on its owning thread.
    // Never close the ordinary browser. Minimize the sensitive frame now.
    // The UI thread also checks this generation before presenting a frame.
    unsafe {
        if conceal {
            GENERATION.fetch_add(1, Ordering::AcqRel);
            let mut mode = WDA_NONE;
            if message != WM_SIZE
                && GetWindowDisplayAffinity(hwnd, &mut mode) != 0
                && mode != WDA_NONE
            {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        if message == WM_NCDESTROY {
            WTSUnRegisterSessionNotification(hwnd);
            RemoveWindowSubclass(hwnd, Some(events), id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
