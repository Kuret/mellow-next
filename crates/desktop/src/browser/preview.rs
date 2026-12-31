use super::*;

// Synced IDs are UUIDs. This key is local to the page map and never stored
// in preferences, in the recovery list or in a Session command.
pub(super) const KEY: &str = "preview";
pub(super) const UNAVAILABLE: &str = "This action isn’t available in Ladybird Preview.";

pub(super) fn unsupported(op: &Op) -> bool {
    matches!(
        op,
        Op::Mute(..)
            | Op::Sheet(Sheet::Find)
            | Op::FindNext(_)
            | Op::ResetZoom
            | Op::Zoom(_)
            | Op::Menu(Panel::Protection)
            | Op::Web(
                Web::Stop
                    | Web::Zoom(_)
                    | Web::Mute(_)
                    | Web::Find { .. }
                    | Web::Edit(WebEdit::Cut | WebEdit::Copy)
            )
    )
}

pub(super) struct Preview {
    pub(super) previous: String,
    pub(super) activate: bool,
    /// Decided when the pane opens. Trying again after a crash stays in
    /// Ladybird, and an outside link never starts there.
    ladybird: bool,
}

impl Browser {
    pub(super) fn receive_link(&mut self, cx: &mut Cx) {
        if self.core.is_protected()
            || self.linked.is_some()
            || self.preview.is_some()
            || self.closing.is_some()
            || self.switcher.is_some()
            || self.sidebar.locked
            || self.importing
            || self.gate.is_some()
            || self.transfer.is_some()
            || self.mouse_page.is_some()
            || self.resize.is_some()
            || self.editing.is_some()
            || self.menu.is_some()
        {
            return;
        }
        let Some(link) = self.inbox.receive() else {
            return;
        };
        self.show_preview(link, false, cx);
    }

    /// The tab itself keeps its page and engine. Only the address of an
    /// ordinary tab on display can open, never one the engine hasn't confirmed.
    pub(super) fn ladybird_source(&self, id: &str) -> Option<&Row> {
        if ladybird::configured().is_none()
            || self.core.is_isolated()
            || self.sidebar.locked
            || self.importing
            || self.linked.is_some()
            || self.preview.is_some()
        {
            return None;
        }
        let row = self.row(id)?;
        let address = self.pages.get(id)?.settled_address()?;
        (address == row.url).then_some(row)
    }

    pub(super) fn try_ladybird(&mut self, id: &str, revision: &str, cx: &mut Cx) {
        if self.revision != self.core.revision() {
            self.update_side(cx);
        }
        // A redirect, a form or another device can change the tab while
        // the menu is open.
        let Some(dest) = self
            .ladybird_source(id)
            .filter(|row| row.navigation_id == revision)
            .and_then(|row| mellow_address::page(&row.url))
        else {
            self.tell("This tab changed. Choose Try in Ladybird again.");
            return;
        };
        self.mouse_page = None;
        self.resize = None;
        self.selection.clear();
        self.show_preview(dest, true, cx);
    }

    pub(super) fn in_ladybird(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| p.ladybird)
    }

    fn show_preview(&mut self, link: mellow_address::Destination, ladybird: bool, cx: &mut Cx) {
        // A native video can cover the GPUI window and delay its next
        // render. Dismiss it when Preview takes over the current page.
        if let Some(page) = self.page_mut() {
            page.leave_fullscreen();
        }
        self.dismiss();
        self.message = None;
        self.edge = None;
        self.outlet = None;
        self.peek = false;
        self.layout = None;
        self.preview = Some(Preview {
            previous: std::mem::replace(&mut self.active, KEY.into()),
            activate: !ladybird,
            ladybird,
        });
        self.spawn_preview(link);
        cx.notify();
    }

    fn spawn_preview(&mut self, dest: mellow_address::Destination) {
        let page = if self.in_ladybird() {
            let helper = ladybird::configured();
            Page::ladybird(dest, helper.as_deref(), self.content, self.scale)
        } else {
            Page::preview(dest, &self.sidebar.global_engine, self.content, self.scale)
        };
        self.pages.insert(KEY.into(), page);
    }

    pub(super) fn preview_reload(&mut self, address: String, cx: &mut Cx) {
        if self.preview.is_none() {
            return;
        }
        if let Some(link) = mellow_address::page(&address) {
            self.retire(KEY, cx);
            self.spawn_preview(link);
            cx.notify();
        }
    }

    pub(super) fn end_preview(&mut self, cx: &mut Cx) {
        let Some(preview) = self.preview.take() else {
            return;
        };
        self.retire(KEY, cx);
        self.active = preview.previous;
        self.mouse_page = None;
        self.message = None;
        self.dismiss();
        // Reconcile without selecting. The previous tab might be a sleeping
        // remote page, an edited recovery copy, or gone by now.
        self.update_side(cx);
        cx.notify();
    }

    /// The only address Keep can save. Nothing Ladybird reports leaves its pane.
    pub(super) fn preview_address(&self) -> Option<&str> {
        self.preview.as_ref().filter(|p| !p.ladybird)?;
        self.pages.get(KEY)?.detached_address()
    }

    /// Keep is the only transition from the temporary page to a synced tab.
    /// Apply this at command dispatch too, including keyboard shortcuts.
    pub(super) fn preview_op(&self, op: &Op) -> bool {
        match op {
            Op::Menu(Panel::Media(state)) => state.stopping(),
            Op::Media(capture::Action::Stop(_)) => true,
            Op::Mute(id, _) | Op::Close(id) | Op::Retry(id) | Op::Edit(Edit::Close, id, _) => {
                id == KEY
            }
            Op::Menu(Panel::Discard(id)) => id == KEY,
            Op::Menu(
                Panel::Keep(_) | Panel::Destination(_) | Panel::Protection | Panel::Page(..),
            )
            | Op::KeepIsolated(..)
            | Op::KeepProtected(..)
            | Op::Keep(..)
            | Op::Sheet(Sheet::Go | Sheet::Find)
            | Op::Web(_)
            | Op::Copy(_)
            | Op::Paste
            | Op::FindNext(_)
            | Op::ResetZoom
            | Op::Zoom(_)
            | Op::Minimize
            | Op::ZoomWindow
            | Op::Fullscreen
            | Op::Exit
            | Op::Disabled => true,
            Op::Submit => matches!(self.editing, Some(Sheet::Go | Sheet::Find)),
            _ => false,
        }
    }

    pub(super) fn preview_rail(&self, cx: &mut Cx) -> Div {
        let p = self.theme;
        let ladybird = self.in_ladybird();
        let keep = self.preview_address().map(str::to_owned);
        let ready = keep.is_some();
        let title = self
            .page()
            .map(|p| p.document.title.clone())
            .unwrap_or_default();
        let engine = self.page().map(Page::engine_label).unwrap_or_default();
        let note = if ladybird {
            "Ladybird is experimental and has no ad blocker here. Don’t sign in or enter personal data. This page stays out of history and sync."
        } else if self
            .page()
            .is_some_and(|p| !p.loading && p.document.private_result && p.failure.is_none())
        {
            "This page can’t be kept. Go back to the link you want to keep."
        } else if self.page().is_some_and(Page::guard_edits) {
            "Keep opens just the address. Any text you entered here will be lost."
        } else {
            "This page stays out of history and sync. Keep opens its address in a new tab."
        };
        let details = vbox()
            .w_full()
            .px(px(9.))
            .gap(px(7.))
            .mt(px(17.))
            .child(
                hbox()
                    .gap(px(8.))
                    .text_color(p.accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        icon(if ladybird { "flask-conical" } else { "eye" }, 16.)
                            .text_color(p.accent),
                    )
                    .child(if ladybird {
                        "Ladybird Preview"
                    } else {
                        "Preview"
                    }),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .max_h(px(60.))
                    .overflow_hidden()
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(p.sub)
                    .line_height(px(18.))
                    .child(note),
            );
        let button = |id: &'static str,
                      glyph: &'static str,
                      label: &'static str,
                      op: Op,
                      accent: bool,
                      enabled: bool,
                      cx: &mut Cx| {
            let ink = if accent { p.panel } else { p.ink };
            center()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .w_full()
                .h(px(36.))
                .flex_none()
                .gap(px(8.))
                .text_color(ink)
                .font_weight(FontWeight::MEDIUM)
                .rounded(px(9.))
                .bg(if accent { p.accent } else { p.field })
                .child(icon(glyph, 15.).text_color(ink))
                .child(label)
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.opacity(0.82))
                        .on_click(cx.listener(move |this, _, w, cx| this.run(op.clone(), w, cx)))
                })
                .when(!enabled, |el| el.opacity(0.43))
        };
        vbox()
            .flex_1()
            .min_h_0()
            .gap(px(7.))
            .child(
                vbox()
                    .id("preview-details")
                    .overflow_y_scroll()
                    .min_h_0()
                    .flex_1()
                    .child(details),
            )
            .child(
                hbox()
                    .pl(px(8.))
                    .w_full()
                    .mb(px(4.))
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .text_color(p.quiet)
                            .truncate()
                            .child(engine),
                    )
                    .when(!ladybird, |line| {
                        line.child(self.tool(
                            "preview-find",
                            "search",
                            "Find in page",
                            Op::Sheet(Sheet::Find),
                            cx,
                        ))
                    }),
            )
            .when(!ladybird, |rail| {
                rail.child(button(
                    "keep-url",
                    "folder-input",
                    "Keep…",
                    keep.map(|url| Op::Menu(Panel::Keep(url)))
                        .unwrap_or(Op::Disabled),
                    true,
                    ready,
                    cx,
                ))
            })
            .child(button(
                "dismiss-preview",
                "x",
                "Dismiss",
                Op::Close(KEY.into()),
                false,
                true,
                cx,
            ))
    }
}
