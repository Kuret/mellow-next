//! Observe that the user edited a page, never the field or its value. This
//! module also runs in the sandboxed renderer. It cannot reach the session.
use cef::*;

#[path = "secondary.rs"]
mod secondary;

// An echo on the renderer's main thread includes a blocked document in
// the health check. It has no JavaScript endpoint or connection to the UI.
pub const PULSE: &str = "MellowPulse";

pub fn reply(message: &ProcessMessage) -> Option<std::num::NonZeroU32> {
    if CefString::from(&message.name()).to_string() != PULSE {
        return None;
    }
    let args = message.argument_list()?;
    (args.size() == 1).then(|| std::num::NonZeroU32::new(args.int(0) as u32))?
}

pub const EDITED: &str = "MellowInput";
pub const IME_BLUR: &str = "MellowCompositionBlur";

// Create the listener in a closure before any page script runs. No global
// bridge object is installed. Neither message contains page text.
const LISTENER: &str = r#"(notify => {
    // A site may focus another field during composition. Chromium commits
    // the old preedit itself on blur. Invalidate any late IME updates even
    // if compositionend has already run by the time blur fires.
    let composing;
    addEventListener("compositionstart", event => {
        if (event.isTrusted) composing = event.target;
    }, true);
    addEventListener("blur", event => {
        if (!event.isTrusted || composing !== event.target) return;
        composing = undefined;
        notify(true);
    }, true);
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
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> i32 {
            let kind = if arguments.is_some_and(|args| !args.is_empty()) { IME_BLUR } else { EDITED };
            if let Some(frame) = v8_context_get_current_context().and_then(|ctx|ctx.frame())
                && let Some(mut message) = process_message_create(Some(&CefString::from(kind))) {
                frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            }
            1
        }
    }
}

wrap_render_process_handler! {
    struct Observe;
    impl RenderProcessHandler {
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if source == ProcessId::BROWSER
                && let (Some(frame), Some(message)) = (frame.as_deref(), message.as_deref())
                && frame.is_main()==1 && super::compare::inspect(frame, message)
            {
                return 1;
            }
            if source == ProcessId::BROWSER
                && let (Some(frame), Some(message)) = (frame, message)
                && frame.is_main() == 1
                && reply(message).is_some()
                && let Some(mut response) = message.copy()
            {
                frame.send_process_message(ProcessId::BROWSER, Some(&mut response));
                return 1;
            }
            0
        }
        fn on_context_created(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            let (Some(frame), Some(ctx)) = (frame, context) else {return};
            let url = CefString::from(&frame.url()).to_string();
            if !matches!(url.split(':').next(), Some("http" | "https" | "about")) {
                #[cfg(all(target_os = "linux", feature = "experimental-ubo"))]
                super::ubo::links::listen(&url,frame,ctx);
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
        #[cfg(all(target_os = "linux", feature = "experimental-ubo"))]
        fn on_before_command_line_processing(
            &self,
            kind: Option<&CefString>,
            line: Option<&mut CommandLine>,
        ) {
            super::ubo::configure(kind, line);
        }
        fn browser_process_handler(&self)->Option<BrowserProcessHandler>{Some(secondary::SinglePage::new())}
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(Observe::new())
        }
    }
}
