//! One typed question from the browser process to the main-frame renderer.
//! No callbacks or properties are installed on the page's window.
use super::*;
use mellow_surface::compare::{Probe, Reason, Reply};

const NAME: &str = "MellowCompare";

fn send(frame: &cef::Frame, to: ProcessId, payload: &str) -> bool {
    let Some(mut message) = process_message_create(Some(&CefString::from(NAME))) else {
        return false;
    };
    let Some(args) = message.argument_list() else {
        return false;
    };
    if args.set_string(0, Some(&CefString::from(payload))) != 1 {
        return false;
    }
    frame.send_process_message(to, Some(&mut message));
    true
}

fn read(message: &ProcessMessage) -> Option<String> {
    if CefString::from(&message.name()).to_string() != NAME {
        return None;
    }
    let args = message.argument_list()?;
    if args.size() != 1 {
        return None;
    }
    Some(CefString::from(&args.string(0)).to_string())
}

pub(super) fn query(browser: &Browser, state: &State, query: Probe) {
    if state.tools.is_none()
        && env::var_os("MELLOW_PROFILE").is_none()
        && let Some(frame) = browser.main_frame()
        && web_url(&CefString::from(&frame.url()).to_string())
        && send(&frame, ProcessId::RENDERER, &query.json())
    {
        return;
    }
    state.emit(WebEvent::Compared(Reply::stopped(query.id, Reason::Page)));
}

pub(super) fn receive(message: &ProcessMessage) -> Option<Reply> {
    Reply::parse(&read(message)?)
}

// The CEF renderer task executes outside on_context_created. Always exit
// the context on this same thread, including after a JS exception.
fn evaluate(ctx: &V8Context, query: Probe) -> Option<Reply> {
    if ctx.is_valid() != 1 || ctx.enter() != 1 {
        return None;
    }
    let mut value = None;
    let mut exception = None;
    let ok = ctx.eval(
        Some(&CefString::from(query.expression().as_str())),
        None,
        1,
        Some(&mut value),
        Some(&mut exception),
    );
    let answer = if ok == 1
        && let Some(value) = value
        && value.is_string() == 1
    {
        Reply::parse(&CefString::from(&value.string_value()).to_string())
            .filter(|reply| reply.id() == query.id)
    } else {
        None
    };
    ctx.exit();
    answer
}

pub(super) fn inspect(frame: &cef::Frame, message: &ProcessMessage) -> bool {
    let Some(query) = read(message).and_then(|json| Probe::parse(&json)) else {
        return false;
    };
    let result = if web_url(&CefString::from(&frame.url()).to_string()) {
        frame.v8_context().and_then(|ctx| evaluate(&ctx, query))
    } else {
        None
    };
    let reply = result.unwrap_or_else(|| Reply::stopped(query.id, Reason::Page));
    send(frame, ProcessId::BROWSER, &reply.json())
}
