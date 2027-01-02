use super::keys::flags;
use super::*;
use gpui::Styled;
/// Stays on screen for as long as such a page is open.
const UNFILTERED: &str = "No blocking · Not signed in · Nothing is kept";
const STOPPED: &str = "Dangerous page stopped";
const STOPPED_WHY: &str = "This site is on a list of sites that spread harmful software or steal passwords. Mellow Next didn’t open it.";

impl Browser {
    pub(super) fn rectangles(&self) -> Vec<(String, Rect)> {
        if self.presenting() {
            return vec![(self.active.clone(), self.content)];
        }
        if let Some(layout) = &self.layout {
            layout
                .panes
                .iter()
                .map(|r| (r.tab.clone(), layout::viewport(self.content, r)))
                .collect()
        } else if self.active.is_empty() {
            vec![]
        } else {
            vec![(self.active.clone(), self.content)]
        }
    }
    fn start_page(&self, cx: &mut Cx) -> Div {
        let p = self.theme;
        let art = self.prefs.wallpaper;
        let foreground = if art { rgb(0xffffff) } else { p.ink };
        let secondary = if art { rgba(0xf6f7ffe6) } else { p.sub };
        let height = f32::from(self.content.size.height);
        let width = (f32::from(self.content.size.width) - 44.).clamp(196., 406.);
        let small = height < 580.;
        let type_size = if small { 54. } else { 74. };
        let offset = (height * 0.31 - if small { 59. } else { 78. }).max(32.);
        let panel = if art { rgba(0x18223d59) } else { p.field };
        let field = hbox()
            .id("start-search")
            .role(Role::Button)
            .aria_label("Search or enter an address")
            .w(px(width))
            .h(px(46.))
            .gap(px(11.))
            .px(px(15.))
            .rounded(px(13.))
            .cursor_text()
            .text_size(px(14.))
            .text_color(secondary)
            .bg(panel)
            .border_1()
            .border_color(if art { rgba(0xffffff45) } else { p.line })
            .hover(move |s| s.bg(if art { rgba(0x14203f83) } else { p.hover }))
            .child(icon("search", 17.).text_color(secondary))
            .child(ellipsis("Search or enter an address"))
            .when(width > 316., |e| {
                e.child(keycap(
                    if cfg!(target_os = "macos") {
                        "⌘ L"
                    } else {
                        "Ctrl L"
                    },
                    secondary,
                ))
            })
            .on_click(cx.listener(|this, _, w, cx| this.run(Op::Sheet(Sheet::New), w, cx)));
        let radius = if self.full { 0. } else { 11. };
        let mut start = place(self.content)
            .rounded(px(radius))
            .bg(if art { rgb(0x465784) } else { p.canvas })
            .overflow_hidden();
        if art {
            start = start.child(
                img(self.wallpaper.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded(px(radius)),
            );
        }
        let info = vbox()
            .absolute()
            .top(px(offset))
            .w_full()
            .items_center()
            .child(
                div()
                    .text_size(px(type_size))
                    .font_weight(FontWeight::LIGHT)
                    .text_color(foreground)
                    .line_height(px(type_size + 5.))
                    .child(self.time.clone()),
            )
            .child(
                div()
                    .mt(px(1.))
                    .text_size(px(14.))
                    .text_color(secondary)
                    .line_height(px(21.))
                    .child(self.date.clone()),
            )
            .when(!self.docked() && !self.peek, |info| {
                info.child(div().mt(px(if small { 16. } else { 25. })).child(field))
            });
        start = start.child(info).children(self.cookie_card(cx));
        start.child(
            div().absolute().right(px(15.)).bottom(px(14.)).child(
                self.tool(
                    "customize",
                    "settings-2",
                    "Customize",
                    Op::Menu(Panel::Settings),
                    cx,
                )
                .size(px(32.))
                .rounded(px(10.))
                .text_color(secondary)
                .when(art, |el| el.bg(rgba(0xffffff13))),
            ),
        )
    }

    fn panel_message(
        &self,
        id: &str,
        label: &str,
        glyph: &'static str,
        action: &'static str,
        op: Op,
        cx: &mut Cx,
    ) -> Div {
        let p = self.theme;
        let title = self.row(id).map(|r| r.host.clone()).unwrap_or_default();
        vbox()
            .size_full()
            .justify_center()
            .items_center()
            .text_color(p.sub)
            .gap(px(11.))
            .child(self.site_icon(id, 30.))
            .child(
                div()
                    .text_size(px(18.))
                    .text_color(p.ink)
                    .font_weight(FontWeight::SEMIBOLD)
                    .max_w(relative(0.86))
                    .truncate()
                    .child(title),
            )
            .when(!label.is_empty(), |pane| {
                pane.child(
                    div()
                        .max_w(px(390.))
                        .px(px(20.))
                        .text_center()
                        .line_height(px(20.))
                        .child(label.to_owned()),
                )
            })
            .child(
                hbox()
                    .id("start")
                    .role(Role::Button)
                    .aria_label(action)
                    .gap(px(7.))
                    .mt(px(6.))
                    .px(px(15.))
                    .h(px(34.))
                    .text_color(p.ink)
                    .rounded(px(9.))
                    .bg(p.hover)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.line))
                    .child(icon(glyph, 14.).text_color(p.sub))
                    .child(action)
                    .on_click(cx.listener(move |this, _, w, cx| this.run(op.clone(), w, cx))),
            )
    }

    /// Nothing loads before the rules are ready, so the wait needs a reason.
    fn preparing_view(&self, engine: &str) -> Div {
        let p = self.theme;
        let title = format!("Getting blocking ready for {engine}…");
        const WHY: &str = "This can take a while, especially the first time on this device. The page opens by itself.";
        let turning = icon("loader-circle", 26.)
            .text_color(p.accent)
            .with_animation(
                "preparing-turn",
                Animation::new(Duration::from_secs(1)).repeat(),
                |icon, turn| icon.with_transformation(Transformation::rotate(percentage(turn))),
            );
        center().size_full().child(
            vbox()
                .id("preparing")
                .role(Role::Status)
                .aria_label(format!("{title} {WHY}"))
                .items_center()
                .gap(px(11.))
                .text_color(p.sub)
                .child(turning)
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .child(title),
                )
                .child(WHY),
        )
    }

    /// A malware list refused this address. The page before it is still there.
    fn stopped_view(&self, id: &str, url: &str, page: &Page, cx: &mut Cx) -> Div {
        let p = self.theme;
        let host = mellow_address::page(url).map_or_else(String::new, |page| page.host);
        let (glyph, label, op) = if page.document.has_committed() && !page.crashed() {
            (
                "arrow-left",
                "Go back",
                Op::Filter(blocking::Action::Dismiss(id.to_owned())),
            )
        } else {
            ("x", "Close tab", Op::Close(id.to_owned()))
        };
        vbox()
            .size_full()
            .justify_center()
            .items_center()
            .text_color(p.sub)
            .gap(px(11.))
            .child(icon("shield-alert", 32.).text_color(p.danger))
            .child(
                div()
                    .id("stopped-page")
                    .role(Role::Alert)
                    .aria_label(format!("{STOPPED} {host}. {STOPPED_WHY}"))
                    .text_size(px(18.))
                    .text_color(p.ink)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(STOPPED),
            )
            .child(
                div()
                    .max_w(relative(0.86))
                    .text_color(p.ink)
                    .truncate()
                    .child(host),
            )
            .child(
                div()
                    .max_w(px(390.))
                    .px(px(20.))
                    .text_center()
                    .line_height(px(20.))
                    .child(STOPPED_WHY),
            )
            .child(
                hbox()
                    .id("leave-stopped")
                    .role(Role::Button)
                    .aria_label(label)
                    .gap(px(7.))
                    .mt(px(6.))
                    .px(px(15.))
                    .h(px(34.))
                    .text_color(p.ink)
                    .rounded(px(9.))
                    .bg(p.hover)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.line))
                    .child(icon(glyph, 14.).text_color(p.sub))
                    .child(label)
                    .on_click(cx.listener(move |this, _, w, cx| this.run(op.clone(), w, cx))),
            )
            .child(self.panel_link(
                "Open anyway…",
                Op::Menu(Panel::ConfirmStopped(id.to_owned(), url.to_owned())),
                cx,
            ))
    }

    fn panel_link(&self, label: &'static str, action: Op, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        hbox()
            .id(label)
            .role(Role::Button)
            .aria_label(label)
            .h(px(32.))
            .px(px(12.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|r| r.bg(p.hover))
            .child(label)
            .on_click(cx.listener(move |this, _, w, cx| this.run(action.clone(), w, cx)))
    }

    fn pane(&self, id: String, bounds: Rect, _window: &mut Window, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let selected = self.active == id;
        let radius = px(
            if self.full && (self.layout.is_none() || self.presenting()) {
                0.
            } else {
                10.
            },
        );
        let mut card = place(bounds)
            .id(format!("pane-{id}"))
            .bg(p.canvas)
            .rounded(radius)
            .overflow_hidden()
            .when(!self.full, |c| c.shadow(vec![p.subtle()]));
        let Some(page) = self.pages.get(&id) else {
            let previous = self.recovered().into_iter().find(|(_, page)| {
                page.document.replaced_tab() == Some(id.as_str()) && !page.crashed()
            });
            let mut message = self.panel_message(
                &id,
                if previous.is_some() {
                    "Sync found two different addresses for this tab."
                } else {
                    ""
                },
                "arrow-up-right",
                "Open page",
                Op::Select(id.clone()),
                cx,
            );
            if let Some((local, _)) = previous {
                let key = local.clone();
                message =
                    message.child(self.panel_link("Return to previous page", Op::Select(key), cx));
            }
            return card.child(message);
        };
        if let Some(at) = page.stalled() {
            let (glyph, action, op) = if self.preview.is_some() {
                ("x", "Dismiss Preview", Op::Close(id.clone()))
            } else if page.document.detached() {
                ("copy", "Copy address", Op::Copy(page.document.url.clone()))
            } else {
                (
                    "rotate-cw",
                    "Restart page…",
                    Op::Menu(Panel::ConfirmRestart(id.clone(), at)),
                )
            };
            return card.child(self.panel_message(
                &id,
                "This page isn’t responding. Mellow Next will keep waiting.",
                glyph,
                action,
                op,
                cx,
            ));
        }
        if let Some(url) = &page.blocking.stopped {
            return card.child(self.stopped_view(&id, url, page, cx));
        }
        if page.blocking.unusable {
            let mut panel = self.panel_message(
                &id,
                "Mellow Next couldn’t load its blocking rules, so it didn’t open this page.",
                "rotate-cw",
                "Try again",
                Op::Retry(id.clone()),
                cx,
            );
            if self.preview.is_none() && self.row(&id).is_some() && !self.core.is_protected() {
                panel = panel.child(self.panel_link(
                    "Open without blocking…",
                    Op::Menu(Panel::ConfirmUnfiltered(id)),
                    cx,
                ));
            }
            return card.child(panel);
        }
        if let Some(message) = &page.failure {
            if page.crashed() && page.document.detached() && self.preview.is_none() {
                return card.child(self.panel_message(
                    &id,
                    "This recovered page stopped. You can still copy its address.",
                    "copy",
                    "Copy address",
                    Op::Copy(page.document.url.clone()),
                    cx,
                ));
            }
            let mut panel = self.panel_message(
                &id,
                message,
                "rotate-cw",
                "Try again",
                Op::Retry(id.clone()),
                cx,
            );
            if page.crashed()
                && self.preview.is_none()
                && self.row(&id).is_some()
                && self.tab_engines().available().count() > 1
            {
                panel = panel.child(self.panel_link(
                    "Choose an engine",
                    Op::Menu(Panel::Engine(Edit::TabEngine, id)),
                    cx,
                ));
            }
            return card.child(panel);
        }
        if let Some(ticket) = page.attachment {
            return card.child(self.attachment_view(&id, ticket, cx));
        }
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        let native = page.native_view(_window, cx);
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        let mounted = native.is_some();
        #[cfg(not(all(target_os = "macos", feature = "mac-webkit-tabs")))]
        let mounted = false;
        if let Some(image) = &page.image {
            card = card.child(
                img(image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill)
                    .rounded(radius),
            );
        } else if !mounted {
            card = card.child(if page.preparing() {
                self.preparing_view(page.engine)
            } else {
                center().size_full().child(self.site_icon(&id, 27.))
            });
        }
        #[cfg(all(target_os = "macos", feature = "mac-webkit-tabs"))]
        if let Some(view) = native {
            card = card.child(self.native_tab(&id, view, cx));
        }
        card = card.children(accessibility::document(page, selected, cx));
        if !self.presenting() && self.layout.is_some() && selected {
            card = card.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .border_2()
                    .border_color(p.accent),
            );
        }
        if page.blocking.unfiltered {
            card = card.child(
                center().absolute().top(px(12.)).left_0().w_full().child(
                    hbox()
                        .id("unfiltered-page")
                        .role(Role::Status)
                        .aria_label(UNFILTERED)
                        .gap(px(8.))
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(9.))
                        .bg(p.danger)
                        .text_color(p.panel)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .shadow_md()
                        .child(icon("shield-off", 14.).text_color(p.panel))
                        .child(UNFILTERED),
                ),
            );
        }
        if page.loading {
            card = card.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h(px(2.))
                    .w(relative(0.36))
                    .bg(p.accent),
            );
        }
        let note = page
            .switching()
            .map(|name| format!("Starting {name}…   Esc to cancel"))
            .unwrap_or_else(|| page.hover.clone());
        if !note.is_empty() {
            card = card.child(
                div()
                    .absolute()
                    .bottom(px(5.))
                    .left(px(5.))
                    .px(px(8.))
                    .py(px(4.))
                    .max_w(relative(0.92))
                    .rounded(px(6.))
                    .text_size(px(11.))
                    .text_color(p.ink)
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.line)
                    .truncate()
                    .child(note),
            );
        }
        if mounted {
            // The focused AppKit view owns text input, selection and IME.
            return card;
        }
        if selected
            && self.question.is_none()
            && self.picker.is_none()
            && self.editing.is_none()
            && self.menu.is_none()
            && self.gate.is_none()
            && self.transfer.is_none()
            && !self.importing
        {
            let entity = cx.entity();
            let focus = self.focus.clone();
            card = card.child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, cx| {
                        w.handle_input(&focus, ElementInputHandler::new(b, entity), cx);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        for (mouse, button) in [
            (MouseButton::Left, WebButton::Left),
            (MouseButton::Right, WebButton::Right),
            (MouseButton::Middle, WebButton::Middle),
        ] {
            let tab = id.clone();
            card = card.on_mouse_down(
                mouse,
                cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                    this.focus.focus(w, cx);
                    this.selection.clear();
                    if this.active != tab {
                        this.active = tab.clone();
                        this.saved();
                    }
                    if let Some(page) = this.pages.get_mut(&tab) {
                        page.window_grip = None;
                        page.motion(e.position);
                        page.action(Web::Click {
                            button,
                            down: true,
                            count: e.click_count.clamp(1, 3) as u8,
                            modifiers: flags(e.modifiers),
                        });
                    }
                    let candidate = (button == WebButton::Left
                        && e.click_count == 1
                        && flags(e.modifiers) == 0
                        && e.position.y <= bounds.top() + bounds.size.height * 0.2)
                        .then_some(e.position);
                    this.mouse_page = Some((tab.clone(), button, candidate));
                    cx.notify();
                }),
            );
        }
        let hover = id.clone();
        let scroll = id.clone();
        card.cursor(page.cursor)
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                if !inside && let Some(page) = this.pages.get_mut(&hover) {
                    page.action(Web::Leave);
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, _| {
                if this.mouse_page.is_none()
                    && let Some(p) = this.pages.get_mut(&id)
                {
                    p.motion(e.position);
                }
            }))
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, w, cx| {
                let d = e.delta.pixel_delta(px(40.));
                if e.modifiers.control || e.modifiers.platform {
                    this.run(Op::Zoom(if d.y > px(0.) { 10 } else { -10 }), w, cx);
                    return;
                }
                if let Some(page) = this.pages.get_mut(&scroll) {
                    page.motion(e.position);
                    let (x, y) = (-f32::from(d.x) as f64, -f32::from(d.y) as f64);
                    page.input(if matches!(e.delta, ScrollDelta::Lines(_)) {
                        Input::Wheel(x, y)
                    } else {
                        Input::Scroll(x, y)
                    });
                }
                cx.stop_propagation();
            }))
    }

    pub(super) fn draw_pages(
        &mut self,
        mut root: Stateful<Div>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let rects = self.rectangles();
        self.scale = w.scale_factor();
        self.resume_covered(&rects);
        let reading = self.can_read(w);
        for (id, page) in &mut self.pages {
            let shown = rects.iter().find(|(key, _)| key == id).map(|v| v.1);
            if id != &self.active {
                page.decline_capture();
            }
            let focused = shown.is_some()
                && id == &self.active
                // Keep the selected form focused behind browser chrome. The
                // menu/editor still owns all keyboard, pointer and IME input.
                && matches!(self.editing, None | Some(Sheet::LoginInput(_)))
                && self.switcher.is_none()
                && matches!(self.menu, None | Some((Panel::Logins(_), _)))
                && self.gate.is_none()
                && self.transfer.is_none()
                && !self.importing
                && w.is_window_active();
            page.display(
                shown.is_some(),
                focused,
                shown.unwrap_or_default(),
                self.presentation.resize_scale(self.scale),
            );
            page.read_page(reading);
        }
        if rects.is_empty() {
            return root.child(self.start_page(cx));
        }
        for (id, bounds) in rects {
            let zone = if cx.has_active_drag() {
                self.split_zone(&id, bounds, cx)
            } else {
                None
            };
            root = root.child(self.pane(id, bounds, w, cx)).children(zone);
        }
        root = root.children(self.field_button(cx));
        if !self.presenting()
            && let Some(grid) = &self.layout
        {
            let p = self.theme;
            for (i, d) in grid.dividers.iter().enumerate() {
                let id = d.id.clone();
                let vertical = d.vertical;
                let b = layout::grip(self.content, d);
                let grip = place(b)
                    .id(("grip", i))
                    .occlude()
                    .rounded_full()
                    .cursor(if vertical {
                        CursorStyle::ResizeUpDown
                    } else {
                        CursorStyle::ResizeLeftRight
                    })
                    .hover(move |s| {
                        s.bg(Rgba {
                            a: 0.46,
                            ..p.accent
                        })
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(grid) = &this.layout
                                && let Some(d) = grid.dividers.iter().find(|r| r.id == id)
                            {
                                this.resize = Some(Resize::Divider {
                                    layout: grid.clone(),
                                    id: id.clone(),
                                    percent: if e.click_count == 2 {
                                        50
                                    } else {
                                        d.first_percent
                                    },
                                });
                            }
                        }),
                    );
                root = root.child(grip);
            }
        }
        root
    }
}
