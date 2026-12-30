//! DOM fullscreen borrows an existing F11 window or changes it temporarily.
//! GPUI can report the OS transition several frames after a request.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum WindowMode {
    #[default]
    Inline,
    Entering(Instant),
    Owned,
    Borrowed,
    Restoring(Instant),
}

#[derive(Default)]
pub(super) struct Presentation {
    window: WindowMode,
    page: Option<Instant>,
    notice: Option<Instant>,
    covered: Option<Covered>,
}

// Only neighbours that were already displaying a page can follow a
// navigation on exit. A pane added by a peer has never been opened here.
struct Covered {
    owner: String,
    grid: String,
    live: HashSet<String>,
    follow: HashSet<String>,
}

impl Presentation {
    pub(super) fn forget_panes(&mut self) {
        self.covered = None;
    }

    pub(super) fn covered(&self, id: &str) -> bool {
        self.covered.as_ref().is_some_and(|c| c.live.contains(id))
    }

    pub(super) fn defer_follow(&mut self, id: &str) {
        if let Some(c) = &mut self.covered
            && c.live.contains(id)
        {
            c.follow.insert(id.to_owned());
        }
    }

    pub(super) fn keep_panes(&mut self, owner: &str, layout: Option<&Layout>) {
        let Some(c) = &mut self.covered else { return };
        let Some(grid) = layout.filter(|g| g.grid_id == c.grid && owner == c.owner) else {
            self.forget_panes();
            return;
        };
        c.live.retain(|id| grid.panes.iter().any(|r| r.tab == *id));
        c.follow.retain(|id| c.live.contains(id));
    }
}

#[derive(PartialEq, Eq, Debug)]
enum Action {
    Toggle,
    ExitPage,
    Wait,
    None,
}

const TIMEOUT: Duration = Duration::from_secs(3);

impl WindowMode {
    fn update(&mut self, requested: bool, native: bool, now: Instant) -> Action {
        use WindowMode::*;
        match *self {
            Inline if !requested => return Action::None,
            Inline if native => *self = Borrowed,
            Inline => {
                *self = Entering(now);
                return Action::Toggle;
            }
            Entering(start) if !native => {
                if now.duration_since(start) < TIMEOUT {
                    return Action::Wait;
                }
                *self = Inline;
                return Action::ExitPage;
            }
            Owned | Borrowed if !native => {
                // The user exited through the OS. Never pull the window back.
                *self = Inline;
                return Action::ExitPage;
            }
            Borrowed if !requested => *self = Inline,
            Borrowed => (),
            Entering(_) | Owned if requested => *self = Owned,
            Entering(_) | Owned => {
                *self = Restoring(now);
                return Action::Toggle;
            }
            Restoring(start) => {
                if native && now.duration_since(start) < TIMEOUT {
                    return Action::Wait;
                }
                *self = Inline;
                return self.update(requested, native, now);
            }
        }
        Action::None
    }
}

impl Presentation {
    // Removing the sidebar before the OS resizes the window would send
    // two resizes within one frame. Chromium can stop delivering video
    // frames during that second resize. Paint at the new bounds now but
    // keep the engine viewport until the native transition completes.
    pub(super) fn resize_scale(&self, scale: f32) -> Option<f32> {
        match self.window {
            WindowMode::Entering(_) | WindowMode::Restoring(_) => None,
            WindowMode::Inline | WindowMode::Owned | WindowMode::Borrowed => Some(scale),
        }
    }

    pub(super) fn hide_notice(&mut self) -> bool {
        if self
            .notice
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(4))
        {
            self.notice = None;
            return true;
        }
        false
    }
}

impl Browser {
    pub(super) fn presenting(&self) -> bool {
        self.presentation.page.is_some()
    }

    pub(super) fn exit_presentation(&mut self) -> bool {
        if !self.presenting() && self.page().is_none_or(|p| p.fullscreen.is_none()) {
            return false;
        }
        if let Some(page) = self.page_mut() {
            page.leave_fullscreen();
        }
        true
    }

    pub(super) fn resume_covered(&mut self, rects: &[(String, Rect)]) {
        if self.presenting() || self.presentation.covered.is_none() {
            return;
        }
        self.presentation
            .keep_panes(&self.active, self.layout.as_ref());
        if let Some(c) = self.presentation.covered.take() {
            if c.follow.is_empty() {
                return;
            }
            if !self.core.can_resume_following() || self.core.revision() != self.revision {
                self.presentation.covered = Some(c);
                return;
            }
            for (id, bounds) in rects {
                if c.follow.contains(id) && !self.pages.contains_key(id) {
                    self.load_pane(id.clone(), *bounds, true);
                }
            }
        }
    }

    pub(super) fn update_presentation(&mut self, w: &Window) {
        let native = w.is_fullscreen();
        let now = Instant::now();
        let eligible = !self.sidebar.locked
            && self.gate.is_none()
            && self.editing.is_none()
            && self.transfer.is_none()
            && !self.importing
            && self.switcher.is_none()
            && self.resize.is_none()
            && self.closing.is_none();
        let mut requested = None;
        for (id, page) in &mut self.pages {
            let Some(token) = page.fullscreen else {
                continue;
            };
            if eligible
                && id == &self.active
                && page.visible
                && !page.crashed()
                && page.stalled().is_none()
                && !page.document.detached()
                && page.switching().is_none()
                && page.fullscreen_origin().is_some()
                && (self.presentation.page == Some(token) || w.is_window_active())
            {
                requested = Some(token);
            } else {
                page.leave_fullscreen();
            }
        }
        match self
            .presentation
            .window
            .update(requested.is_some(), native, now)
        {
            Action::Toggle => {
                w.toggle_fullscreen();
                w.request_animation_frame();
            }
            Action::Wait => w.request_animation_frame(),
            Action::ExitPage => {
                self.exit_presentation();
                requested = None;
            }
            Action::None => (),
        }
        if self.presentation.page != requested {
            if requested.is_some() && self.presentation.page.is_none() {
                self.presentation.covered = self.layout.as_ref().map(|grid| Covered {
                    owner: self.active.clone(),
                    grid: grid.grid_id.clone(),
                    live: grid
                        .panes
                        .iter()
                        .filter(|r| {
                            r.tab != self.active
                                && self.pages.get(&r.tab).is_some_and(|p| {
                                    p.visible && !p.crashed() && !p.document.detached()
                                })
                        })
                        .map(|r| r.tab.clone())
                        .collect(),
                    follow: HashSet::new(),
                });
            }
            self.presentation.page = requested;
            self.presentation.notice = requested.map(|_| now);
        }
        if requested.is_some() {
            self.edge = None;
            self.outlet = None;
            self.peek = false;
        }
        self.full = native || requested.is_some();
    }

    pub(super) fn fullscreen_notice(&self, cx: &mut Cx) -> Option<Div> {
        self.presentation.notice?;
        let site = self.page()?.fullscreen_origin()?;
        let caption = format!("{site} · Press Esc to exit full screen");
        Some(
            center().absolute().top(px(18.)).w_full().child(
                hbox()
                    .id("exit-fullscreen")
                    .role(Role::Button)
                    .aria_label(caption.clone())
                    .occlude()
                    .cursor_pointer()
                    .px(px(15.))
                    .h(px(38.))
                    .max_w(relative(0.94))
                    .gap(px(10.))
                    .bg(rgb(0x20232b))
                    .rounded(px(11.))
                    .shadow_md()
                    .text_color(rgb(0xfafaff))
                    .child(icon("maximize", 16.))
                    .child(ellipsis(caption))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.exit_presentation();
                        cx.notify();
                    })),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Action::*, Presentation, TIMEOUT, WindowMode};
    use std::time::Instant;

    #[test]
    fn only_resize_the_page_at_the_settled_window_size() {
        let mut p = Presentation::default();
        let now = Instant::now();
        assert_eq!(p.resize_scale(1.0), Some(1.0));
        assert_eq!(p.window.update(true, false, now), Toggle);
        assert_eq!(p.resize_scale(1.0), Option::None);
        assert_eq!(p.window.update(true, false, now), Wait);
        assert_eq!(p.resize_scale(1.0), Option::None);
        assert_eq!(p.window.update(true, true, now), None);
        assert_eq!(p.resize_scale(1.5), Some(1.5));
        assert_eq!(p.window.update(false, true, now), Toggle);
        assert_eq!(p.resize_scale(1.5), Option::None);
        assert_eq!(p.window.update(false, false, now), None);
        assert_eq!(p.resize_scale(1.0), Some(1.0));
        assert_eq!(p.window.update(true, true, now), None);
        assert_eq!(p.resize_scale(1.0), Some(1.0));
        assert_eq!(p.window.update(false, true, now), None);
        assert_eq!(p.window.update(true, false, now), Toggle);
        assert_eq!(p.window.update(true, false, now + TIMEOUT), ExitPage);
        assert_eq!(p.resize_scale(1.0), Some(1.0));
    }

    #[test]
    fn one_toggle_per_os_transition_including_early_escape() {
        let mut mode = WindowMode::default();
        let now = Instant::now();
        assert_eq!(mode.update(true, false, now), Toggle);
        assert_eq!(mode.update(true, false, now), Wait);
        assert_eq!(mode.update(false, false, now), Wait);
        assert_eq!(mode.update(false, true, now), Toggle);
        assert_eq!(mode.update(false, true, now), Wait);
        assert_eq!(mode.update(false, false, now), None);
    }

    #[test]
    fn preserve_f11_and_honor_manual_exit() {
        let mut mode = WindowMode::default();
        let now = Instant::now();
        assert_eq!(mode.update(true, true, now), None);
        assert_eq!(mode.update(false, true, now), None);
        assert_eq!(mode.update(true, false, now), Toggle);
        assert_eq!(mode.update(true, true, now), None);
        assert_eq!(mode.update(true, false, now), ExitPage);
        assert_eq!(mode.update(false, false, now), None);
        assert_eq!(mode.update(true, false, now), Toggle);
        assert_eq!(mode.update(true, false, now + TIMEOUT), ExitPage);
    }
}
