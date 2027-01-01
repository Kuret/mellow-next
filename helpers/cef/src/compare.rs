//! Only issue comparison requests for a pane of a linked comparison. It
//! can share its process and profile with tabs that never get one.
use super::{
    edits::compare::{read, send},
    *,
};
use mellow_surface::compare::{Probe, Reason, Reply};

pub(super) fn query(browser: &Browser, state: &State, query: Probe) {
    if state.tools.is_none()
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
