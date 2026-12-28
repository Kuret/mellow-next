use crate::Output;
use std::{
    cell::Cell,
    ffi::{CString, c_char, c_int},
    rc::Rc,
};
use webkit6::{
    InputMethodContext, WebView,
    ffi::WebKitInputMethodContext,
    glib::translate::{ToGlibPtr, from_glib_full},
    prelude::*,
};

unsafe extern "C" {
    fn mellow_input_new() -> *mut WebKitInputMethodContext;
    fn mellow_input_update(
        ctx: *mut WebKitInputMethodContext,
        text: *const c_char,
        start: u32,
        end: u32,
        initial: c_int,
    );
    fn mellow_input_end(ctx: *mut WebKitInputMethodContext, text: *const c_char, cancel: c_int);
}

// All calls run on the GTK thread. Each page owns a separate native
// input context. Never forward a field's surrounding text to the shell.
#[derive(Clone)]
pub struct Input(InputMethodContext);

impl Input {
    pub fn install(web: &WebView, out: Output, scale: Rc<Cell<f64>>) -> Self {
        // SAFETY: the constructor transfers one reference to a new subclass.
        let context: InputMethodContext = unsafe { from_glib_full(mellow_input_new()) };
        context.connect_local("mellow-caret", false, move |args| {
            let coord = |i: usize| {
                (f64::from(args[i].get::<i32>().unwrap_or_default()) / scale.get()).round() as u32
            };
            out.send(mellow_surface::WebEvent::CompositionBounds {
                x: coord(1),
                y: coord(2),
                height: coord(3).max(1),
            });
            None
        });
        web.set_input_method_context(Some(&context));
        Self(context)
    }

    pub fn update(&self, text: String, start: u32, end: u32, initial: bool) {
        if let Ok(value) = CString::new(text) {
            // SAFETY: arguments are valid for the call. The native object
            // copies the string. The protocol checks both UTF-16 offsets.
            unsafe {
                mellow_input_update(
                    self.0.to_glib_none().0,
                    value.as_ptr(),
                    start,
                    end,
                    initial.into(),
                )
            }
        }
    }

    // When the document moves focus it has already resolved its preedit.
    // Emitting preedit-finished now would edit the old field again.
    pub fn abandon(&self) {
        self.0.reset();
    }

    pub fn end(&self, commit: Option<String>, cancel: bool) {
        let Ok(value) = commit.map(CString::new).transpose() else {
            return;
        };
        // SAFETY: null means use the current preedit. A non-null pointer
        // belongs to value, which outlives this synchronous signal.
        unsafe {
            mellow_input_end(
                self.0.to_glib_none().0,
                value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                cancel.into(),
            )
        }
    }
}
