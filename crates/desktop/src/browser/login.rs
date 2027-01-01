//! Keep a manual password manager handoff local to one document. Nothing
//! opens the manager or reads a vault. Only normal OS input reaches the page.
use super::*;
use mellow_desktop::page::{LoginTarget, SignIn};

pub(super) enum Typing {
    Page(SignIn),
    Paused,
}

pub(super) fn help(origin: &str) -> &'static str {
    if !origin.starts_with("https://") {
        return "Use made-up details on this test page. Check the site, then choose a sign-in field on the main page. Typing pauses if the page changes.";
    }
    if cfg!(target_os = "windows") {
        "Check the site before you start sign-in mode. Select a field on the main page, then open your password manager. In 1Password, Ctrl+Shift+Space opens Quick Access. Check the field again before using Auto-Type. Typing pauses if the page changes."
    } else if cfg!(target_os = "macos") {
        "Check the site before you start sign-in mode. Select a field on the main page, then find the login in your password manager. Check the selected field before pasting. Typing pauses if the page changes."
    } else {
        "Check the site before you start sign-in mode. Select a field on the main page, then open your password manager. In 1Password, Ctrl+Shift+Space opens Quick Access. Check the selected field before pasting. Typing pauses if the page changes."
    }
}

impl Browser {
    fn login_page(&self) -> Option<&Page> {
        if self.core.is_isolated()
            || self.sidebar.locked
            || self.preview.is_some()
            || self.gate.is_some()
            || self.question.is_some()
            || self.picker.is_some()
            || self.importing
            || self.transfer.is_some()
            || self.linked.is_some()
            || self.switcher.is_some()
            || self.closing.is_some()
        {
            return None;
        }
        self.page()
    }

    pub(super) fn password_menu(&self) -> Option<Panel> {
        self.native_menu().or_else(|| self.manual_menu())
    }

    pub(super) fn manual_menu(&self) -> Option<Panel> {
        Some(Panel::Passwords(self.login_page()?.login_target()?))
    }

    pub(super) fn start_login(&mut self, target: LoginTarget, w: &Window) {
        if w.is_window_active()
            && self.login_page().is_some()
            && let Some(session) = self.page_mut().and_then(|page| page.begin_login(target))
        {
            self.typing = Some(Typing::Page(session));
        } else {
            self.tell("The page changed. Check the site again.");
        }
    }

    // Losing OS focus is expected while using a password manager. Losing
    // the original document, pane or input destination is terminal even
    // if the old tab comes back. Never redirect a partial entry to Finder.
    pub(super) fn review_typing(&mut self) -> bool {
        if let Some(Typing::Page(target)) = &self.typing
            && (!matches!(&self.menu, None | Some((Panel::Page(..), _)))
                || self.editing.is_some()
                || !self
                    .login_page()
                    .is_some_and(|page| page.accepts_login(target)))
        {
            self.typing = Some(Typing::Paused);
        }
        !matches!(self.typing, Some(Typing::Paused))
    }

    pub(super) fn accepts_typing(&mut self, w: &Window) -> bool {
        self.typing.is_none() || self.review_typing() && w.is_window_active()
    }

    pub(super) fn login_field_ready(&self) -> bool {
        match &self.typing {
            None => true,
            Some(Typing::Paused) => false,
            Some(Typing::Page(session)) => self
                .login_page()
                .is_some_and(|page| page.accepts_login(session) && page.has_login_field()),
        }
    }

    pub(super) fn typing_indicator(&self, cx: &mut Cx) -> Option<AnyElement> {
        let p = self.theme;
        let (text, color) = match self.typing.as_ref()? {
            Typing::Page(_) if !self.login_field_ready() => ("Select a field", p.sub),
            Typing::Page(_) => ("Sign-in mode", p.accent),
            Typing::Paused => ("Typing paused", p.danger),
        };
        let floating = !self.docked();
        Some(
            hbox()
                .id("finish-login")
                .role(Role::Button)
                .aria_label(format!("{text}. End sign-in mode with Escape."))
                .flex_none()
                .when(floating, |r| {
                    r.absolute()
                        .bottom(px(18.))
                        .when(!self.prefs.right_side, |r| r.right(px(18.)))
                        .when(self.prefs.right_side, |r| r.left(px(18.)))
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
                .child(icon("key-round", 15.).text_color(color))
                .child(ellipsis(text))
                .child(caption("Done · Esc", p.sub))
                .cursor_pointer()
                .hover(|r| r.bg(p.field))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.typing = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}
