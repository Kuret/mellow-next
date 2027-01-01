//! Observe that the user edited a page, never the field or its value. This
//! module also runs in the sandboxed renderer. It cannot reach the session.
use cef::*;

// The Mac renderer has its own entry point. Keep these handlers here so
// every renderer gets them without importing the browser process's State.
#[path = "edits/focus.rs"]
pub(super) mod focus;
#[path = "edits/private.rs"]
pub(super) mod private;
#[path = "secondary.rs"]
mod secondary;

// An echo on the renderer's main thread includes a blocked document in
// the health check. It has no JavaScript endpoint or connection to the UI.
pub const PULSE: &str = "MellowPulse";
pub const RENDERER: &str = "MellowRendererProcess";

// Only a native request on the current main frame can produce this reply.
// A process ID is meaningful inside its namespace, not across the whole host.
fn identify(frame: &Frame, message: &ProcessMessage) -> bool {
    if CefString::from(&message.name()).to_string() != RENDERER {
        return false;
    }
    if let Some(mut response) = process_message_create(Some(&CefString::from(RENDERER)))
        && let Some(args) = response.argument_list()
        && args.set_int(0, std::process::id() as i32) == 1
    {
        frame.send_process_message(ProcessId::BROWSER, Some(&mut response));
    }
    true
}

pub(super) fn number(message: &ProcessMessage, expected: &str) -> Option<std::num::NonZeroU32> {
    if CefString::from(&message.name()).to_string() != expected {
        return None;
    }
    let args = message.argument_list()?;
    (args.size() == 1).then(|| std::num::NonZeroU32::new(args.int(0) as u32))?
}

pub const EDITED: &str = "MellowInput";
pub const IME_BLUR: &str = "MellowCompositionBlur";
pub const IME_READY: &str = "MellowCompositionReady";

// Create the listener in a closure before any page script runs. No global
// bridge object is installed. None of the messages contain page text.
pub const WINDOW_GRIP: &str = "MellowWindowGrip";
const LISTENER: &str = concat!(
    r#"(notify => {
"#,
    include_str!("../../../crates/surface/src/window-grip.js"),
    r#"
    addEventListener("mousedown", event => {
        mellowWindowGrip(event, window, (x,y) => notify(false,false,x,y));
    }, true);
    // A site may focus another field during composition. Chromium commits
    // the old preedit itself on blur. Invalidate any late IME updates even
    // if compositionend has already run by the time blur fires.
    let composing, revision = 0, active = false;
    addEventListener("compositionstart", event => {
        if (!event.isTrusted) return;
        composing = event.target;
        active = true;
        revision++;
    }, true);
    // A conversion and its commit can arrive together. A site may
    // change focus in its input listener. A task (not a microtask)
    // runs after the edit, its listeners and the resulting blur.
    const { port1, port2 } = new MessageChannel();
    const acknowledge = port2.postMessage.bind(port2);
    port1.onmessage = event => {
        if (active && event.data === revision) notify(false, false);
    };
    addEventListener("compositionupdate", event => {
        if (event.isTrusted && active && composing === event.target) acknowledge(++revision);
    }, true);
    addEventListener("compositionend", event => {
        if (event.isTrusted && composing === event.target) active = false;
    }, true);
    addEventListener("blur", event => {
        if (!event.isTrusted || composing !== event.target) return;
        active = false;
        composing = undefined;
        notify(true);
    }, true);
    addEventListener("mouseup", event => {
        if (event.isTrusted) notify(false, false, false);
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
        // Navigating away cleared the tab's edit flag. This cached document
        // still owns its draft, even if the user never types in it again.
        if (sent && event.isTrusted && event.persisted) notify();
    }, true);
})"#
);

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
            let kind = match arguments.map_or(0, |args| args.len()) {
                0 => EDITED,
                1 => IME_BLUR,
                2 => IME_READY,
                4 => {
                    if let Some(frame)=v8_context_get_current_context().and_then(|ctx|ctx.frame())
                        && frame.is_main()==1
                        && let Some(mut message)=process_message_create(Some(&CefString::from(WINDOW_GRIP)))
                        && let Some(args)=message.argument_list()
                        && let Some([_,_,Some(x),Some(y)])=arguments
                        && x.is_int()==1 && y.is_int()==1
                        && args.set_int(0,x.int_value())==1 && args.set_int(1,y.int_value())==1
                    {
                        frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
                    }
                    return 1;
                }
                _ => {
                    if let Some(frame) = v8_context_get_current_context().and_then(|ctx|ctx.frame()) {
                        focus::released(&frame);
                    }
                    return 1;
                }
            };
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
        fn on_focused_node_changed(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            node: Option<&mut Domnode>,
        ) {
            if let Some(frame) = frame {
                focus::focused(frame, node.as_deref());
            }
        }

        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            source: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            if source == ProcessId::BROWSER
                && let (Some(frame), Some(message)) = (frame.as_deref(), message.as_deref())
                && let Some(revision) = number(message, focus::SELECTION)
            {
                focus::selected(frame, revision.get() as i32);
                return 1;
            }
            if source == ProcessId::BROWSER
                && let (Some(frame), Some(message)) = (frame.as_deref(), message.as_deref())
                && frame.is_main()==1 && identify(frame, message)
            {
                return 1;
            }
            if source == ProcessId::BROWSER
                && let (Some(frame), Some(message)) = (frame, message)
                && frame.is_main() == 1
                && number(message, PULSE).is_some()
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
            private::install(frame, ctx);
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

// The previous patched Chromium used SQLite for both stores. Stock CEF
// otherwise drops that data, signing people out. These rollout stages keep
// existing SQLite databases and create new ones in LevelDB. Recheck both
// formats and the default feature parameters at every Chromium upgrade.
fn storage_features(existing: &str) -> String {
    let mut features: Vec<_> = existing.split(',').filter(|s| !s.is_empty()).collect();
    for name in ["DomStorageSqliteNewDatabases", "IdbSqliteOnDiskRollout"] {
        if !features
            .iter()
            .any(|entry| entry.split(['<', ':']).next() == Some(name))
        {
            features.push(name);
        }
    }
    features.join(",")
}

#[test]
fn preserve_existing_browser_features_when_enabling_storage_compatibility() {
    let once = storage_features("Existing<Trial,Other:option/value");
    assert_eq!(
        once,
        "Existing<Trial,Other:option/value,DomStorageSqliteNewDatabases,IdbSqliteOnDiskRollout"
    );
    assert_eq!(storage_features(&once), once);
}

/// Fix the native theme before Chromium reads the system's own. This never
/// turns on the separate feature that darkens pages without dark styles.
fn configure_browser(kind: Option<&CefString>, line: Option<&mut CommandLine>) {
    if kind.is_none_or(|kind| kind.to_string().is_empty())
        && let Some(line) = line
    {
        let key = CefString::from("enable-features");
        let value = storage_features(&CefString::from(&line.switch_value(Some(&key))).to_string());
        line.remove_switch(Some(&key));
        line.append_switch_with_value(Some(&key), Some(&CefString::from(value.as_str())));
        let name = match mellow_surface::ColorScheme::from_env().unwrap_or_default() {
            mellow_surface::ColorScheme::Light => "force-light-mode",
            mellow_surface::ColorScheme::Dark => "force-dark-mode",
        };
        line.append_switch(Some(&CefString::from(name)));
    }
}

pub(super) type Schedule = Option<std::sync::Arc<dyn Fn(i64) + Send + Sync>>;

wrap_app! {
    pub struct Observer {
        schedule: Schedule,
    }
    impl App {
        fn on_before_command_line_processing(
            &self,
            kind: Option<&CefString>,
            line: Option<&mut CommandLine>,
        ) {
            configure_browser(kind, line);
        }
        fn browser_process_handler(&self)->Option<BrowserProcessHandler>{Some(secondary::SinglePage::new(self.schedule.clone()))}
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(Observe::new())
        }
    }
}
