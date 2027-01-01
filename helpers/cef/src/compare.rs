//! Only issue comparison requests for a pane of a linked comparison. It
//! can share its process and profile with tabs that never get one.
use super::{
    edits::compare::{read, send},
    *,
};
use mellow_surface::compare::{Probe, Reason, Reply};

pub(super) fn query(browser: &Browser, state: &State, query: Probe) {
    if state.tools.is_none() {
        let message = query.json();
        if query.frame.is_empty() {
            if let Some(frame) = browser.main_frame()
                && web_url(&CefString::from(&frame.url()).to_string())
                && send(&frame, ProcessId::RENDERER, &message)
            {
                return;
            }
        } else if below(browser, |frame| send(frame, ProcessId::RENDERER, &message)) {
            return;
        }
    }
    state.emit(WebEvent::Compared(Reply::stopped(query.id, Reason::Page)));
}

// A frame can have its own renderer process, and only the page inside it
// knows its place. Ask all of them. The ones that aren't meant stay silent.
fn below(browser: &Browser, mut ask: impl FnMut(&cef::Frame) -> bool) -> bool {
    let mut ids = CefStringList::new();
    browser.frame_identifiers(Some(&mut ids));
    let mut asked = false;
    for id in ids.into_iter().take(512) {
        if let Some(frame) = browser.frame_by_identifier(Some(&CefString::from(id.as_str())))
            && frame.is_main() == 0
        {
            asked |= ask(&frame);
        }
    }
    asked
}

pub(super) fn receive(message: &ProcessMessage) -> Option<Reply> {
    Reply::parse(&read(message)?)
}
