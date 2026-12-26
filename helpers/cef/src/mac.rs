use anyhow::{Result, ensure};
use cef::{
    application_mac::{CefAppProtocol, CrAppControlProtocol, CrAppProtocol},
    library_loader::LibraryLoader,
};
use objc2::{
    ClassType, MainThreadMarker, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObjectProtocol},
};
use objc2_app_kit::{NSApplication, NSEvent};
use std::cell::Cell;

thread_local! {
    static DISPATCHING: Cell<Bool> = const { Cell::new(Bool::NO) };
}

// The GPUI app lives in a separate process. CEF requires its own NSApplication
// subclass to mark nested event dispatch on the main thread.
define_class!(
    #[unsafe(super(NSApplication))]
    struct MellowCefApp;

    impl MellowCefApp {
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
