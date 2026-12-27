//! These are OS and clipboard-manager hints. Prefer the locally rendered QR
//! when possible and never copy an invitation without an explicit request.
#[cfg(windows)]
pub(super) fn write(value: &str) -> bool {
    use arboard::{Clipboard, SetExtWindows};
    Clipboard::new()
        .and_then(|mut clip| clip.set().exclude_from_monitoring().text(value))
        .is_ok()
}

#[cfg(target_os = "linux")]
pub(super) fn write(value: &str) -> bool {
    use arboard::{Clipboard, SetExtLinux};
    use std::cell::RefCell;
    // On X11 the object serving a selection must outlive the click. On
    // Wayland the source offers x-kde-passwordManagerHint with the text.
    thread_local! {
        static SOURCE: RefCell<Option<Clipboard>> = const { RefCell::new(None) };
    }
    SOURCE.with_borrow_mut(|source| {
        if source.is_none() {
            *source = Clipboard::new().ok();
        }
        source
            .as_mut()
            .is_some_and(|clip| clip.set().exclude_from_history().text(value).is_ok())
    })
}

#[cfg(target_os = "macos")]
pub(super) fn write(value: &str) -> bool {
    use objc2::{ClassType, msg_send, rc::Retained};
    use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    // SAFETY: GPUI runs this handler on the main thread. The class method
    // returns an autoreleased pasteboard, possibly nil without a GUI session.
    let board: Option<Retained<NSPasteboard>> =
        unsafe { msg_send![NSPasteboard::class(), generalPasteboard] };
    let Some(board) = board else {
        return false;
    };
    board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    let hint = NSString::from_str("org.nspasteboard.ConcealedType");
    // SAFETY: AppKit provides this immutable pasteboard type constant.
    let plain = unsafe { NSPasteboardTypeString };
    board.setString_forType(&NSString::from_str(""), &hint)
        && board.setString_forType(&NSString::from_str(value), plain)
}
