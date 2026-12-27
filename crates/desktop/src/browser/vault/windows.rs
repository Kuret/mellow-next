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

/// Install on the GUI thread before showing any protected content. There
/// are no pointers to Rust state in the subclass and no cross-thread calls.
pub(super) fn protect(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return false;
    };
    let hwnd = win.hwnd.get() as HWND;
    // SAFETY: GPUI owns a live top-level HWND on the current thread. The
    // subclass function is static and removes itself on WM_NCDESTROY.
    unsafe {
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0
            && SetWindowSubclass(hwnd, Some(events), 1, 0) != 0
            && WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0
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
    // Hide synchronously, then let GPUI release the browser in its event loop.
    unsafe {
        if conceal {
            ShowWindow(hwnd, SW_HIDE);
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        if message == WM_NCDESTROY {
            WTSUnRegisterSessionNotification(hwnd);
            RemoveWindowSubclass(hwnd, Some(events), id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
