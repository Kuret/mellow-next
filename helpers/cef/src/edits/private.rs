//! A one-way channel from our isolated worlds to the browser process. CDP
//! replies reach every observer, so a submitted login never travels there.
//! The page's own world never receives this function.
use cef::*;

/// The name of the function in an isolated world.
pub(crate) const SEND: &str = "mellowPrivate";
/// Arguments are the installation and the offer's metadata as JSON.
pub(crate) const OFFERED: &str = "MellowLoginOffered";
/// The installation and ticket, then a username and password if released.
pub(crate) const RELEASED: &str = "MellowLoginReleased";

/// True only for a live main frame context that is not the page's.
fn isolated(frame: &Frame, context: &mut V8Context) -> bool {
    frame.is_valid() == 1
        && frame.is_main() == 1
        && context.is_valid() == 1
        && frame
            .v8_context()
            .is_some_and(|page| page.is_valid() == 1 && page.is_same(Some(context)) == 0)
}

fn message(arguments: &[Option<V8Value>]) -> Option<ProcessMessage> {
    let name = match arguments.len() {
        2 | 4 if arguments[1].as_ref()?.is_int() == 1 => RELEASED,
        2 => OFFERED,
        _ => return None,
    };
    let message = process_message_create(Some(&CefString::from(name)))?;
    let list = message.argument_list()?;
    for (index, value) in arguments.iter().enumerate() {
        let value = value.as_ref()?;
        let stored = if value.is_int() == 1 && index < 2 {
            list.set_int(index, value.int_value())
        } else if value.is_string() == 1 && index > 0 {
            list.set_string(index, Some(&CefString::from(&value.string_value())))
        } else {
            0
        };
        if stored != 1 {
            return None;
        }
    }
    Some(message)
}

wrap_v8_handler! {
    struct Send;
    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> i32 {
            // Check the world again. A mistake during installation must not
            // turn into a channel for the page.
            if let Some(mut context) = v8_context_get_current_context()
                && let Some(frame) = context.frame()
                && isolated(&frame, &mut context)
                && let Some(mut message) = arguments.and_then(message)
            {
                frame.send_process_message(ProcessId::BROWSER, Some(&mut message));
            }
            1
        }
    }
}

pub(super) fn install(frame: &Frame, context: &mut V8Context) {
    if CefString::from(&frame.url())
        .to_string()
        .starts_with("https://")
        && isolated(frame, context)
        && let Some(global) = context.global()
    {
        let name = CefString::from(SEND);
        let mut send = v8_value_create_function(Some(&name), Some(&mut Send::new()));
        global.set_value_bykey(Some(&name), send.as_mut(), V8Propertyattribute::default());
    }
}
