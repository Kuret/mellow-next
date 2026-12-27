//! Observe that the user edited a page, never the field or its value. This
//! module also runs in the sandboxed renderer. It cannot reach the session.
use cef::*;

#[path = "secondary.rs"]
mod secondary;

pub const EDITED: &str = "MellowInput";

// Create the listener in a closure before any page script runs. No global
// bridge object is installed. Frames only send one empty notification.
const LISTENER: &str = r#"(notify => {
    let sent = false;
    const mark = event => {
        if (!event.isTrusted || sent) return;
        sent = true;
        notify();
    };
    addEventListener("input", mark, true);
    addEventListener("change", mark, true);
    addEventListener("pageshow", event => {
        if (event.isTrusted && event.persisted) sent = false;
    }, true);
})"#;

wrap_v8_handler! {
    struct Changed;
    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            _arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> i32 {
            if let Some(frame) = v8_context_get_current_context().and_then(|ctx|ctx.frame())
                && let Some(mut message) = process_message_create(Some(&CefString::from(EDITED))) {
                frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            }
            1
        }
    }
}

wrap_render_process_handler! {
    struct Observe;
    impl RenderProcessHandler {
        fn on_context_created(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            let (Some(frame), Some(ctx)) = (frame, context) else {return};
            let url = CefString::from(&frame.url()).to_string();
            if !matches!(url.split(':').next(), Some("http" | "https" | "about")) {
                return;
            }
            let mut listener = None;
            let mut exception = None;
            if ctx.eval(Some(&CefString::from(LISTENER)), None, 1, Some(&mut listener), Some(&mut exception)) == 1
                && let Some(listener) = listener
                && let Some(notify) = v8_value_create_function(Some(&CefString::from("edited")), Some(&mut Changed::new())) {
                listener.execute_function_with_context(Some(ctx),None,Some(&[Some(notify)]));
            }
        }
    }
}

wrap_app! {
    pub struct Observer;
    impl App {
        fn browser_process_handler(&self)->Option<BrowserProcessHandler>{Some(secondary::SinglePage::new())}
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(Observe::new())
        }
    }
}
