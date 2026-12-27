use super::*;

// Synced IDs are UUIDs. This key is local to the page map and never stored
// in preferences, in the recovery list or in a Session command.
pub(super) const KEY: &str = "preview";

pub(super) struct Preview {
    pub(super) previous: String,
    pub(super) activate: bool,
}

impl Browser {
    pub(super) fn receive_link(&mut self, cx: &mut Cx) {
        if self.preview.is_some()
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
        self.dismiss();
        self.message = None;
        self.edge = None;
        self.outlet = None;
        self.peek = false;
        self.layout = None;
        self.preview = Some(Preview {
            previous: std::mem::replace(&mut self.active, KEY.into()),
            activate: true,
        });
        self.spawn_preview(link);
        cx.notify();
    }

    fn spawn_preview(&mut self, dest: mellow_address::Destination) {
        let page = Page::preview(dest, &self.sidebar.global_engine, self.content, self.scale);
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

    pub(super) fn preview_address(&self) -> Option<&str> {
        self.preview.as_ref()?;
        self.pages.get(KEY)?.detached_address()
    }

    pub(super) fn keep_preview(&mut self, url: String, space: String, folder: String, cx: &mut Cx) {
        // The menu could have been open across a redirect, a POST, or a peer
        // moving the chosen folder. Recheck both the page and the destination.
        if self.preview_address() != Some(&url) {
            self.tell("The page changed. Choose Keep again for its current address.");
            return;
        }
        match self.core.open_in_folder(space.clone(), folder, url) {
            Ok(visit) => {
                self.end_preview(cx);
                if self.sidebar.space_id != space {
                    self.switch_space(space, cx);
                }
                self.select(visit.id, cx);
            }
            Err(e) => self.tell(e.to_string()),
        }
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
                Panel::Keep(_) | Panel::Destination(_, _) | Panel::Protection | Panel::Page(..),
            )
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
        let keep = self.preview_address().map(str::to_owned);
        let ready = keep.is_some();
        let title = self
            .page()
            .map(|p| p.document.title.clone())
            .unwrap_or_default();
        let engine = self.page().map(Page::engine_label).unwrap_or_default();
        let note = if self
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
                    .child(icon("eye", 16.).text_color(p.accent))
                    .child("Preview"),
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
                    .child(self.tool(
                        "preview-find",
                        "search",
                        "Find in page",
                        Op::Sheet(Sheet::Find),
                        cx,
                    )),
            )
            .child(button(
                "keep-url",
                "folder-input",
                "Keep…",
                keep.map(|url| Op::Menu(Panel::Keep(url)))
                    .unwrap_or(Op::Disabled),
                true,
                ready,
                cx,
            ))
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
