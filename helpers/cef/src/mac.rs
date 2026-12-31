use anyhow::{Context, Result, ensure};
use cef::{
    application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol},
    library_loader::LibraryLoader,
};
use objc2::{
    ClassType, MainThreadMarker, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, Bool, NSObjectProtocol},
};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
use std::cell::Cell;

// A flood of native events must not starve CEF work or host commands.
const MAX_EVENTS: usize = 32;

thread_local! {
    static QUITTING: Cell<bool> = const { Cell::new(false) };
    static DISPATCHING: Cell<Bool> = const { Cell::new(Bool::NO) };
}

// The GPUI app lives in a separate process. CEF requires its own NSApplication
// subclass to mark nested event dispatch on the main thread.
define_class!(
    #[unsafe(super(NSApplication))]
    struct MellowCefApp;

    impl MellowCefApp {
        // NSApplication would exit immediately. Let the host loop close
        // every view and shut CEF down before this helper exits.
        #[unsafe(method(terminate:))]
        fn request_quit(&self, _sender: Option<&AnyObject>) {
            QUITTING.set(true);
        }

        #[unsafe(method(sendEvent:))]
        unsafe fn dispatch(&self,event:&NSEvent) {
            let previous=DISPATCHING.replace(Bool::YES);
            // SAFETY: this is NSApplication's sendEvent: implementation with
            // the original event, forwarded on the AppKit thread.
            let _:()=unsafe{msg_send![super(self),sendEvent:event]};
            DISPATCHING.set(previous);
        }
    }
    unsafe impl CrAppProtocol for MellowCefApp {
        #[unsafe(method(isHandlingSendEvent))]
        unsafe fn inside_event(&self)->Bool{DISPATCHING.get()}
    }
    unsafe impl CrAppControlProtocol for MellowCefApp {
        #[unsafe(method(setHandlingSendEvent:))]
        unsafe fn change_event(&self,flag:Bool){DISPATCHING.set(flag)}
    }
    unsafe impl CefAppProtocol for MellowCefApp {}
);

pub fn setup() -> Result<LibraryLoader> {
    ensure!(
        MainThreadMarker::new().is_some(),
        "CEF must start on the main thread."
    );
    let loader = LibraryLoader::new(&std::env::current_exe()?, false);
    ensure!(
        loader.load(),
        "The bundled Chromium framework could not load."
    );
    // SAFETY: sharedApplication constructs the singleton for this subclass.
    let app: Retained<NSApplication> =
        unsafe { msg_send![MellowCefApp::class(), sharedApplication] };
    ensure!(
        app.isKindOfClass(MellowCefApp::class()),
        "Unexpected application class."
    );
    Ok(loader)
}

pub fn bundle() -> Result<String> {
    let binary = std::env::current_exe()?.canonicalize()?;
    crate::bundle::containing(&binary)
        .and_then(|path| path.to_str())
        .map(str::to_owned)
        .context("Start Chromium from its own app bundle.")
}

/// Finish the AppKit launch that `NSApplication::run` would otherwise perform.
/// Call this once, after CEF has initialized in the browser process.
pub fn launched() {
    let main = MainThreadMarker::new().expect("AppKit must launch on the main thread.");
    autoreleasepool(|_| NSApplication::sharedApplication(main).finishLaunching());
}

/// Service pending AppKit events without waiting for new ones. CEF's external
/// pump runs only Chromium tasks. Call this on the main thread, outside CEF
/// callbacks, next to each `do_message_loop_work` and before `shutdown`.
pub fn drain() -> bool {
    let main = MainThreadMarker::new().expect("AppKit events belong to the main thread.");
    let app = NSApplication::sharedApplication(main);
    for _ in 0..MAX_EVENTS {
        let handled = autoreleasepool(|_| {
            // SAFETY: Foundation initializes this constant when it loads.
            let mode = unsafe { NSDefaultRunLoopMode };
            // An expired date still lets the run loop service ready sources.
            let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&NSDate::distantPast()),
                mode,
                true,
            );
            if let Some(event) = &event {
                app.sendEvent(event);
            }
            event.is_some()
        });
        if QUITTING.get() {
            return false;
        }
        if !handled {
            break;
        }
    }
    true
}
