//! The part of uBlock Origin support that every process needs. A Mac renderer
//! links only the observer, so nothing here may use the browser process.
//! The popup normally asks Chrome to create a tab in a native window. Report
//! the two local destinations instead. A callback in a closure has no global
//! name, arguments, or access to the profile.
use cef::*;
use std::sync::OnceLock;

/// The verified extension folder. Only the browser process sets this, before
/// CEF reads its command line, in a mode that loads the extension.
pub static EXTENSION: OnceLock<String> = OnceLock::new();

pub fn configure(kind: Option<&CefString>, line: Option<&mut CommandLine>) {
    if kind.is_some_and(|kind| !kind.to_string().is_empty()) {
        return;
    }
    if let (Some(path), Some(line)) = (EXTENSION.get(), line) {
        line.append_switch(Some(&CefString::from("mellow-ublock")));
        line.append_switch_with_value(
            Some(&CefString::from("load-extension")),
            Some(&CefString::from(path.as_str())),
        );
    }
}

pub const DASHBOARD: &str = "MellowBlockerDashboard";
pub const LOGGER: &str = "MellowBlockerLogger";

const LISTEN: &str = r#"
((dashboard, logger) => {
    window.addEventListener("click", event => {
        if (!event.isTrusted) return;
        const href = event.target.closest("a[href]")?.getAttribute("href");
        if (href !== "dashboard.html" && href !== "logger-ui.html#_") return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (href === "dashboard.html") dashboard();
        else logger();
    }, true);
})"#;

wrap_v8_handler! {
    struct Choice { name: &'static str, }
    impl V8Handler {
        fn execute(&self, _name: Option<&CefString>, _object: Option<&mut V8Value>,
            _arguments: Option<&[Option<V8Value>]>, _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>) -> i32 {
            if let Some(frame) = v8_context_get_current_context().and_then(|ctx|ctx.frame())
                && let Some(mut message) = process_message_create(Some(&CefString::from(self.name))) {
                frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            }
            1
        }
    }
}

pub fn popup(url: &str) -> bool {
    url.strip_prefix("chrome-extension://")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(_, page)| page.starts_with("popup-fenix.html?tabId="))
}

pub fn listen(url: &str, frame: &Frame, ctx: &mut V8Context) {
    if frame.is_main() == 0 || !popup(url) {
        return;
    }
    let mut handler = None;
    let mut exception = None;
    let function =
        |name| v8_value_create_function(Some(&CefString::from(name)), Some(&mut Choice::new(name)));
    if ctx.eval(
        Some(&CefString::from(LISTEN)),
        None,
        1,
        Some(&mut handler),
        Some(&mut exception),
    ) == 1
        && let (Some(listener), Some(dashboard), Some(logger)) =
            (handler, function(DASHBOARD), function(LOGGER))
    {
        listener.execute_function_with_context(
            Some(ctx),
            None,
            Some(&[Some(dashboard), Some(logger)]),
        );
    }
}
