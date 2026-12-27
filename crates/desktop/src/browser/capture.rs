//! One outstanding request per window. The indicator follows a granted view
//! through tab changes, Preview and parked Spaces. No permission is synced.
use super::*;
use mellow_desktop::page::{Capture, CaptureStage::*};
use mellow_host::{CaptureId, Devices};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PanelState {
    Enable { tab: String, origin: String },
    Review(Capture),
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    Listen { tab: String, origin: String },
    Cancel(CaptureId),
    Allow(Capture),
    Stop(CaptureId),
}

fn device_name(devices: Devices) -> &'static str {
    match devices {
        Devices::Camera => "Camera",
        Devices::Microphone => "Microphone",
        Devices::Both => "Camera and microphone",
    }
}

fn glyph(devices: Devices) -> &'static str {
    match devices {
        Devices::Microphone => "mic",
        _ => "video",
    }
}

impl PanelState {
    pub fn stopping(&self) -> bool {
        matches!(self, Self::Review(c) if c.active())
    }
    fn origin(&self) -> &str {
        match self {
            Self::Enable { origin, .. } => origin,
            Self::Review(c) => &c.origin,
        }
    }
    pub fn entry(self) -> Entry {
        let label = match &self {
            Self::Enable { .. } => "Camera and microphone",
            Self::Review(c) if c.active() => "Manage device access",
            Self::Review(_) => "Review device request",
        };
        Entry::new("video", label, Op::Menu(Panel::Media(self))).hint("Ctrl Shift M")
    }
    pub fn entries(&self) -> Vec<Entry> {
        let action = |glyph, label, op| Entry::new(glyph, label, Op::Media(op));
        match self {
            Self::Enable { tab, origin } => vec![
                Entry::new("x", "Cancel", Op::Disabled).hint("Esc"),
                action(
                    "shield-check",
                    "Review the next request",
                    Action::Listen {
                        tab: tab.clone(),
                        origin: origin.clone(),
                    },
                ),
            ],
            Self::Review(c) => match c.stage {
                Starting | Listening => vec![action("x", "Cancel", Action::Cancel(c.id))],
                Asked(kind) => vec![
                    action("x", "Block", Action::Cancel(c.id)).hint("Esc"),
                    action(glyph(kind), "Allow once", Action::Allow(c.clone())),
                ],
                Granted(_) | Live(_) => vec![
                    Entry::new("corner-left-up", "Keep access", Op::Disabled).hint("Esc"),
                    action("square", "Stop access and unload page", Action::Stop(c.id)).danger(),
                ],
            },
        }
    }

    pub fn header(&self) -> (String, String) {
        let (title, details) = match self {
            Self::Enable { .. } => (
                "Camera and microphone".to_owned(),
                "For one minute, you can review a request from this page. You still decide whether to allow it.",
            ),
            Self::Review(c) => match c.stage {
                Starting | Listening => (
                    "Waiting for a request".to_owned(),
                    "Use the camera or microphone button on the page. You can review one request within a minute.",
                ),
                Asked(kind) => (
                    format!("{} request", device_name(kind)),
                    "Allow this page to use the requested devices once? Access can continue in the background. Stopping access here unloads the page and discards unsaved changes.",
                ),
                Granted(kind) | Live(kind) => (
                    format!("{} access", device_name(kind)),
                    "To keep your work, end the call on the site. Stopping here unloads the page, discards unsaved changes and cancels its downloads. The shared tab stays in the sidebar.",
                ),
            },
        };
        (title, details.into())
    }

    // Explicit line boundaries protect a long ASCII host from ellipsis
    // and clipping. The last label and port must always be visible.
    pub fn origin_height(&self) -> f32 {
        self.origin().len().div_ceil(28) as f32 * 18. + 26.
    }
    pub fn origin_row(&self, p: Theme) -> Div {
        let origin = self
            .origin()
            .as_bytes()
            .chunks(28)
            .map(|part| String::from_utf8_lossy(part))
            .collect::<Vec<_>>()
            .join("\n");
        div()
            .flex_none()
            .mx(px(6.))
            .mb(px(8.))
            .p(px(9.))
            .rounded(px(9.))
            .bg(p.field)
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .line_height(px(18.))
            .child(origin)
    }
}

impl Browser {
    fn pending_release(&self) -> bool {
        self.storage.releasing_capture()
            || self
                .parked
                .get(&None)
                .is_some_and(|s| s.storage.releasing_capture())
    }

    fn media(&self) -> Option<&Capture> {
        self.pages
            .values()
            .chain(
                self.parked
                    .get(&None)
                    .into_iter()
                    .flat_map(|s| s.pages.values()),
            )
            .find_map(Page::capture)
    }

    pub(super) fn media_panel(&self) -> Option<PanelState> {
        if self.core.is_protected()
            || self.gate.is_some()
            || self.sidebar.locked
            || self.pending_release()
        {
            return None;
        }
        if let Some(c) = self.media() {
            return Some(PanelState::Review(c.clone()));
        }
        if self.core.is_isolated() || self.preview.is_some() {
            return None;
        }
        Some(PanelState::Enable {
            tab: self.active.clone(),
            origin: self.page()?.capture_origin()?,
        })
    }

    pub(super) fn dismiss_media(&mut self) {
        if let Some((Panel::Media(PanelState::Review(c)), _)) = &self.menu
            && matches!(c.stage, Asked(_))
        {
            let id = c.id;
            if let Some(page) = self
                .page_mut()
                .filter(|p| p.capture().is_some_and(|c| c.id == id))
            {
                page.decline_capture();
            }
        }
    }

    pub(super) fn update_media(&mut self) -> bool {
        let pending = self.pending_release();
        let changed = self.releasing_media != pending;
        self.releasing_media = pending;
        if let Some((Panel::Media(current), _)) = &self.menu
            && self.media_panel().as_ref() != Some(current)
        {
            // Never replace a visible action with a different grant button.
            self.menu = None;
            self.pointer = 0;
            return true;
        }
        changed
    }

    pub(super) fn run_media(&mut self, action: Action, w: &Window, cx: &mut Cx) {
        if let Action::Stop(id) = action {
            self.stop_access(id, cx);
            return;
        }
        if self.core.is_isolated()
            || self.preview.is_some()
            || !w.is_window_active()
            || self.pending_release()
        {
            return;
        }
        if self.core.revision() != self.revision {
            self.update_side(cx);
        }
        self.message = None;
        match action {
            Action::Listen { tab, origin } => {
                if tab != self.active
                    || self.media().is_some()
                    || !self
                        .page_mut()
                        .is_some_and(|p| p.listen_for_capture(origin))
                {
                    self.tell("This page can’t request device access right now.");
                }
            }
            Action::Allow(expected) => {
                if !self.page_mut().is_some_and(|p| p.allow_capture(&expected)) {
                    self.tell("The request ended. Try again on the page.");
                }
            }
            Action::Cancel(id) => {
                if let Some(p) = self
                    .page_mut()
                    .filter(|p| p.capture().is_some_and(|c| c.id == id))
                {
                    p.decline_capture();
                }
            }
            Action::Stop(_) => unreachable!(),
        }
    }

    fn stop_access(&mut self, id: CaptureId, cx: &mut Cx) {
        // CEF has no per-track stop on this API. Retire only the owning view
        // and leave its synced tab unloaded. Do not fetch a replacement.
        let find = |pages: &HashMap<String, Page>| {
            pages
                .iter()
                .find(|(_, p)| p.capture().is_some_and(|c| c.active() && c.id == id))
                .map(|(key, _)| key.clone())
        };
        if let Some(key) = find(&self.pages) {
            self.retire(&key, cx);
            if self.active == key && self.row(&key).is_none() {
                self.active.clear();
                self.layout = None;
            }
        } else if let Some(main) = self.parked.get_mut(&None)
            && let Some(key) = find(&main.pages)
            && let Some(mut page) = main.pages.remove(&key)
        {
            page.retire(cx);
        }
        self.update_media();
        cx.notify();
    }

    pub(super) fn media_indicator(&self, cx: &mut Cx) -> Option<AnyElement> {
        if self.core.is_protected() || self.sidebar.locked || self.gate.is_some() {
            return None;
        }
        let p = self.theme;
        let release = self.pending_release();
        let (glyph, name, action, color) = if release {
            ("square", "Stopping access…", "", p.danger)
        } else {
            let short_name = |kind| match kind {
                Devices::Both => "Camera + mic",
                _ => device_name(kind),
            };
            match self.media()?.stage {
                Starting | Listening => ("video", "Waiting for request", "", p.sub),
                Asked(kind) => (glyph(kind), short_name(kind), "Review", p.accent),
                Granted(kind) | Live(kind) => (glyph(kind), short_name(kind), "Stop…", p.danger),
            }
        };
        let right = self.prefs.right_side;
        let floating = !self.docked();
        Some(
            hbox()
                .id("live-media")
                .flex_none()
                .when(floating, |r| {
                    r.absolute()
                        .top(px(17.))
                        .when(!right, |r| r.right(px(18.)))
                        .when(right, |r| r.left(px(18.)))
                        .shadow_md()
                        .w(px(208.))
                })
                .when(!floating, |r| r.w_full().my(px(3.)))
                .occlude()
                .bg(p.panel)
                .border_1()
                .border_color(p.border)
                .h(px(32.))
                .rounded(px(9.))
                .px(px(9.))
                .gap(px(7.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .role(Role::Button)
                .aria_label(format!("{name} {action}"))
                .child(icon(glyph, 15.).text_color(color))
                .child(ellipsis(name))
                .when(!action.is_empty(), |r| r.child(caption(action, color)))
                .when(!release, |r| r.cursor_pointer().hover(|r| r.bg(p.field)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, w, cx| {
                    if let Some(state @ PanelState::Review(_)) = this.media_panel() {
                        this.run(Op::Menu(Panel::Media(state)), w, cx);
                    }
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Asked, Capture, CaptureId, Devices, Live, Op, PanelState};
    #[test]
    fn review_defaults_to_declining_an_unapproved_device() {
        let id = CaptureId::MIN;
        let panel = PanelState::Review(Capture {
            id,
            origin: "https://site.test".into(),
            stage: Asked(Devices::Both),
        });
        let choices = panel.entries();
        assert!(matches!(choices[0].op, Op::Media(Action::Cancel(_))));
        assert!(matches!(choices[1].op, Op::Media(Action::Allow(_))));
        let stop = PanelState::Review(Capture {
            id,
            origin: "https://site.test".into(),
            stage: Live(Devices::Microphone),
        });
        assert_ne!(panel, stop);
        assert!(matches!(stop.entries()[0].op, Op::Disabled));
    }
}
