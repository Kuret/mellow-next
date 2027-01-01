//! Reroute the popup's links to the dashboard and logger into this pane.
//! See `edits::blocker` for the renderer's side.
use super::edits::blocker::{DASHBOARD, LOGGER, popup};
use super::*;
use mellow_surface::BlockerPanel;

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
