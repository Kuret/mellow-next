//! The popup normally asks Chrome to create a tab in a native window.
//! Only the two local destinations get rerouted into this pane. A callback
//! in a closure has no global name, arguments, or access to the profile.
use super::*;
use mellow_surface::BlockerPanel;

const DASHBOARD: &str = "MellowBlockerDashboard";
const LOGGER: &str = "MellowBlockerLogger";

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

fn popup(url: &str) -> bool {
    url.strip_prefix("chrome-extension://")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(_, page)| page.starts_with("popup-fenix.html?tabId="))
}

pub(in crate::worker) fn listen(url: &str, frame: &Frame, ctx: &mut V8Context) {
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

pub(in crate::worker) fn receive(
    state: &State,
    frame: Option<&Frame>,
    message: Option<&ProcessMessage>,
) -> bool {
    let (Some(frame), Some(message)) = (frame, message) else {
        return false;
    };
    let panel = match CefString::from(&message.name()).to_string().as_str() {
        DASHBOARD => BlockerPanel::Dashboard,
        LOGGER => BlockerPanel::Logger,
        _ => return false,
    };
    let url = CefString::from(&frame.url()).to_string();
    if frame.is_main() != 0 && popup(&url) && state.layer.is_entry(&url) {
        *state.layer.requested.lock().unwrap() = Some(panel);
        return true;
    }
    false
}
