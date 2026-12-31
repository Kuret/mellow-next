mod outline;
mod scroll;
use super::*;
pub(super) use outline::{TabList, expand_path};

fn engine_badge(engine: &str, compact: bool) -> &str {
    match (compact, engine) {
        (true, "Chromium") => "Cr",
        (true, "Gecko") => "Ge",
        (true, "WebKit") => "Wk",
        _ => engine,
    }
}

impl Browser {
    pub(super) fn tool(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        op: Op,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        center()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .when(self.menu.is_none() && self.editing.is_none(), |el| {
                el.tooltip(hint(label))
            })
            .size(px(28.))
            .flex_none()
            .rounded(px(7.))
            .cursor_pointer()
            .text_color(p.sub)
            .hover(|s| s.bg(p.hover).text_color(p.ink))
            .active(|s| s.bg(p.line))
            .child(
                icon(glyph, 16.).text_color(if id == "customize" && self.prefs.wallpaper {
                    rgb(0xffffff)
                } else {
                    p.sub
                }),
            )
            .on_click(cx.listener(move |this, _, w, cx| this.run(op.clone(), w, cx)))
    }
    fn caption_button(
        &self,
        glyph: &'static str,
        label: &'static str,
        area: WindowControlArea,
        op: Op,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        let close = area == WindowControlArea::Close;
        let assist = {
            let op = op.clone();
            cx.listener(move |this, _: &(), w, cx| this.run(op.clone(), w, cx))
        };
        center()
            .id(if area == WindowControlArea::Max {
                "window-size"
            } else {
                label
            })
            .group(label)
            .w(px(28.))
            .h(px(26.))
            .rounded(px(6.))
            .text_color(p.sub)
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            // GPUI clicks a focused caption when Enter or Space is released.
            // The press stops here, so the page never sees the same key.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if this.caption_keys.press(&e.keystroke) {
                    cx.stop_propagation();
                }
            }))
            .when(self.menu.is_none() && self.editing.is_none(), |el| {
                el.tooltip(hint(label))
            })
            .window_control_area(area)
            .hover(move |s| {
                if close {
                    s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
                } else {
                    s.bg(p.hover).text_color(p.ink)
                }
            })
            .active(|s| s.bg(p.line))
            .child(
                icon(glyph, if close { 15. } else { 13. })
                    .text_color(p.sub)
                    .group_hover(label, move |s| {
                        s.text_color(if close { rgb(0xffffff) } else { p.ink })
                    }),
            )
            // Keep the text target when a caption is clicked. The maximize
            // button changes its label and can disappear in fullscreen.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    this.focus.focus(w, cx);
                    w.prevent_default();
                }),
            )
            // Without its own action, GPUI turns a screen reader's Invoke into
            // mouse events. The click handler below ignores those on Windows.
            .when(cfg!(target_os = "windows"), |el| {
                el.on_a11y_action(AccessibleAction::Click, move |_, w, cx| assist(&(), w, cx))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                // Let Windows handle its own non-client button release. GPUI
                // still delivers keyboard activation here.
                if !cfg!(target_os = "windows") || !matches!(event, ClickEvent::Mouse(_)) {
                    this.run(op.clone(), w, cx)
                }
            }))
    }
    pub(super) fn top(&self, window: &Window, cx: &mut Cx) -> Div {
        let controls = super::frame::captions(window) && !self.full;
        let mac = cfg!(target_os = "macos") && !self.full && !self.prefs.right_side;
        let p = self.theme;
        let (back, forward) = if let Some(scene) = self.linked.as_deref() {
            (
                scene.history(false).is_some(),
                scene.history(true).is_some(),
            )
        } else {
            (
                self.page().is_some_and(|p| p.back),
                self.page().is_some_and(|p| p.forward),
            )
        };
        let loading = self.page().is_some_and(|p| p.loading);
        let drag = div()
            .flex_1()
            .min_w(px(12.))
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |e, w, _| {
                if !cfg!(target_os = "windows") {
                    if e.click_count == 2 {
                        w.zoom_window();
                    } else {
                        w.start_window_move();
                    }
                }
            });
        let mut row = hbox().h(px(32.)).w_full().flex_none().mb(px(5.));
        if mac {
            row = row.child(div().w(px(70.)).flex_none());
        }
        if !self.sidebar.locked && self.linked.as_ref().is_none_or(|scene| !scene.inspecting()) {
            row = row
                .child(
                    self.tool("back", "arrow-left", "Back", Op::Web(Web::Back), cx)
                        .opacity(if back { 1. } else { 0.45 }),
                )
                .child(
                    self.tool(
                        "forward",
                        "arrow-right",
                        "Forward",
                        Op::Web(Web::Forward),
                        cx,
                    )
                    .opacity(if forward { 1. } else { 0.45 }),
                );
            if self.linked.is_none() {
                row = row.child(if loading && !self.in_ladybird() {
                    self.tool("stop", "x", "Stop loading", Op::Web(Web::Stop), cx)
                } else {
                    self.tool(
                        "reload",
                        "rotate-cw",
                        "Reload",
                        Op::Web(Web::Reload { fresh: false }),
                        cx,
                    )
                });
            }
        }
        row = row.child(drag);
        if controls {
            let max = window.is_maximized();
            row = row
                .child(self.caption_button(
                    "minus",
                    "Minimize",
                    WindowControlArea::Min,
                    Op::Minimize,
                    cx,
                ))
                .child(self.caption_button(
                    if max { "copy" } else { "square" },
                    if max { "Restore" } else { "Maximize" },
                    WindowControlArea::Max,
                    Op::ZoomWindow,
                    cx,
                ))
                .child(self.caption_button(
                    "x",
                    "Close window",
                    WindowControlArea::Close,
                    Op::Exit,
                    cx,
                ));
        } else if !self.sidebar.locked && self.preview.is_none() && self.linked.is_none() {
            row = row.child(
                self.tool(
                    "top-menu",
                    "ellipsis",
                    "Mellow Next menu",
                    Op::Menu(Panel::App),
                    cx,
                )
                .text_color(p.ink),
            );
        }
        row
    }
    fn address(&self, cx: &mut Cx) -> Div {
        let p = self.theme;
        let url = self.url();
        if self.page().is_some_and(|p| p.panel != BlockerPanel::Closed) {
            return hbox()
                .w_full()
                .h(px(35.))
                .rounded(px(9.))
                .flex_none()
                .bg(p.field)
                .border_1()
                .border_color(p.border)
                .px(px(4.))
                .gap(px(4.))
                .child(
                    self.tool(
                        "protect",
                        "shield",
                        "Extension controls",
                        Op::Menu(Panel::Protection),
                        cx,
                    )
                    .size(px(23.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .truncate()
                        .text_color(p.ink)
                        .child(
                            if self.page().is_some_and(|p| p.panel == BlockerPanel::Logger) {
                                "uBlock Origin · Logger"
                            } else {
                                "uBlock Origin"
                            },
                        ),
                )
                .child(
                    self.tool(
                        "back-to-page",
                        "x",
                        "Return to page",
                        Op::Web(Web::Blocker(BlockerPanel::Closed)),
                        cx,
                    )
                    .size(px(23.)),
                );
        }
        let host = mellow_address::page(&url).map(|d| d.host);
        let label = host
            .as_deref()
            .map(|h| {
                h.strip_prefix("www.")
                    .filter(|rest| rest.contains('.'))
                    .unwrap_or(h)
            })
            .unwrap_or("Search or enter an address");
        let protection = self.page().is_none_or(|p| p.shield);
        let mut row = hbox()
            .w_full()
            .h(px(35.))
            .rounded(px(9.))
            .flex_none()
            .bg(p.field)
            .border_1()
            .border_color(p.border)
            .px(px(4.))
            .gap(px(2.));
        // Ladybird has no blocker here, so never show a shield for it.
        if host.is_some() && !self.in_ladybird() {
            row = row.child(
                self.tool(
                    "protect",
                    if self
                        .page()
                        .is_some_and(|p| p.ublock && (!p.blocker_ready || p.crashed()))
                    {
                        "shield"
                    } else if protection {
                        "shield-check"
                    } else {
                        "shield-off"
                    },
                    if self.page().is_some_and(|p| p.ublock) {
                        "uBlock Origin"
                    } else {
                        "Page protections"
                    },
                    Op::Menu(Panel::Protection),
                    cx,
                )
                .size(px(23.)),
            );
        }
        let temporary = self.temporary_restart();
        if temporary {
            row = row.child(
                self.tool(
                    "temporary-tab",
                    "circle-alert",
                    "Temporary session · View site data",
                    Op::Menu(Panel::Sites),
                    cx,
                )
                .size(px(23.)),
            );
        }
        let link = hbox()
            .id("address")
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(8.))
            .role(Role::Button)
            .aria_label(
                host.as_deref()
                    .map(|name| {
                        let scheme = if url.starts_with("https://") {
                            "HTTPS"
                        } else {
                            "HTTP"
                        };
                        format!("Address and search · {scheme} · {name}")
                    })
                    .unwrap_or_else(|| "Address and search".into()),
            )
            .cursor_text()
            .text_color(if host.is_some() { p.ink } else { p.quiet })
            .text_size(px(12.5))
            .when(host.is_none(), |r| {
                r.pl(px(5.)).child(icon("search", 15.).text_color(p.sub))
            })
            .when(url.starts_with("http://"), |r| {
                r.child(icon("triangle-alert", 14.).text_color(p.danger))
            })
            .when(self.menu.is_none() && self.editing.is_none(), |el| {
                el.tooltip(hint(if url.is_empty() {
                    "Search or enter an address".into()
                } else {
                    url.clone()
                }))
            })
            .child(
                ellipsis(label.to_owned())
                    .when(host.is_some(), |address| address.text_ellipsis_start()),
            )
            .on_click(cx.listener(|this, _, w, cx| this.run(Op::Sheet(Sheet::Go), w, cx)));
        row = row.child(link);
        if let Some(page) = self.page()
            && self.row(&self.active).is_some()
        {
            let engine = page.engine;
            // Keep space for the host, especially in a narrow rail or with the HTTP warning.
            let fixed = if engine == "Chromium" { 124 } else { 102 }
                + if url.starts_with("http://") { 22 } else { 0 };
            let compact =
                temporary || label.len() * 6 + fixed > usize::from(self.prefs.sidebar_width);
            row = row.child(
                center()
                    .id("adapter")
                    .role(Role::Button)
                    .aria_label(format!("Rendering engine · {}", page.engine_label()))
                    .flex_none()
                    .h(px(23.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if engine == "Gecko" { p.accent } else { p.sub })
                    .bg(p.hover)
                    .hover(|a| a.bg(p.line).text_color(p.ink))
                    .when(self.menu.is_none() && self.editing.is_none(), |el| {
                        el.tooltip(hint(format!(
                            "{} · Switch rendering engine",
                            page.engine_label()
                        )))
                    })
                    .child(engine_badge(engine, compact))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.run(
                            Op::Menu(Panel::Engine(Edit::TabEngine, this.active.clone())),
                            w,
                            cx,
                        )
                    })),
            );
        } else if host.is_some() {
            row = row.child(
                self.tool("copy-url", "link", "Copy address", Op::Copy(url), cx)
                    .size(px(23.)),
            );
        }
        row
    }

    pub(super) fn site_icon(&self, id: &str, side: f32) -> AnyElement {
        self.icon_for(id, self.row(id), side)
    }

    fn icon_for(&self, id: &str, row: Option<&Row>, side: f32) -> AnyElement {
        let p = self.theme;
        if self.muted.contains(id) {
            return icon("volume-x", side)
                .text_color(p.accent)
                .into_any_element();
        }
        if let Some((revision, imgref)) = self.icons.get(id)
            && row.is_some_and(|row| row.navigation_id == *revision)
        {
            return img(imgref.clone())
                .size(px(side))
                .flex_none()
                .object_fit(ObjectFit::Contain)
                .into_any_element();
        }
        if self.pages.get(id).is_some_and(|page| page.loading) {
            return icon("loader-circle", side)
                .text_color(p.accent)
                .into_any_element();
        }
        if let Some(row) = row
            && !row.host.is_empty()
        {
            let name = row.host.trim_start_matches("www.");
            let k = name
                .bytes()
                .fold(0usize, |x, b| x.wrapping_mul(31).wrapping_add(b as usize));
            let color = tint(k, p.dark);
            return center()
                .size(px(side))
                .flex_none()
                .rounded(px(side * 0.29))
                .bg(Rgba { a: 0.14, ..color })
                .text_size(px(side * 0.67))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(
                    name.chars()
                        .next()
                        .unwrap_or('·')
                        .to_ascii_uppercase()
                        .to_string(),
                )
                .into_any_element();
        }
        icon("globe", side).text_color(p.quiet).into_any_element()
    }

    fn tab_label(&self, id: &str, title: &str) -> String {
        if self.muted.contains(id) {
            format!("{title}, muted")
        } else {
            title.to_owned()
        }
    }

    fn tile(&self, row: &Row, width: f32, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let id = row.id.clone();
        let menu = id.clone();
        let close = id.clone();
        let marked = self.selection.contains(&id);
        let selected = self.active == id || marked;
        let tile = center()
            .id(format!("tile-{id}"))
            .role(Role::Tab)
            .aria_label(self.tab_label(&row.id, &row.title))
            .aria_selected(selected)
            .w(px(width))
            .h(px(40.))
            .flex_none()
            .rounded(px(9.))
            .border_1()
            .cursor_pointer()
            .bg(if selected { p.active } else { p.field })
            .border_color(p.border)
            .when(selected, |t| t.shadow(vec![p.subtle()]))
            .when(marked, |t| t.border_color(p.accent))
            .hover(|s| s.bg(p.active))
            .when(self.menu.is_none() && self.editing.is_none(), |el| {
                el.tooltip(hint(self.tab_label(&row.id, &row.title)))
            })
            .child(self.icon_for(&id, Some(row), 19.))
            .on_click(cx.listener(move |this, e, w, cx| this.click_tab(&id, e, w, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, w, cx| this.tab_context(&menu, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, w, cx| this.run(Op::Close(close.clone()), w, cx)),
            );
        self.movable(tile, row, true, cx)
    }
    fn list_row(&self, row: &Row, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let marked = self.selection.contains(&row.id);
        let selected = self.active == row.id || marked;
        let id = row.id.clone();
        let group: SharedString = format!("item-{id}").into();
        let context = id.clone();
        let folder = row.folder;
        let folded = self.closed.contains(&id);
        let close = id.clone();
        let middle = id.clone();
        let label = if row.title.is_empty() {
            row.host.clone()
        } else {
            row.title.clone()
        };
        let nested = row.depth.min(6) as f32;
        let mut elem = hbox()
            .id(id.clone())
            .group(group.clone())
            .role(if folder { Role::TreeItem } else { Role::Tab })
            .aria_label(if !folder {
                self.tab_label(&id, &label)
            } else if cfg!(target_os = "linux") {
                // The Linux AccessKit adapter omits AT-SPI's expanded state.
                format!("{label}, {}", if folded { "collapsed" } else { "expanded" })
            } else {
                label.clone()
            })
            .aria_selected(selected)
            .when(folder, |el| el.aria_expanded(!folded))
            .h(px(34.))
            .flex_none()
            .w_full()
            .pl(px(9. + nested * 14.))
            .pr(px(6.))
            .gap(px(9.))
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .text_color(if selected { p.ink } else { p.sub })
            .cursor_pointer()
            .hover(|s| s.bg(p.hover).text_color(p.ink))
            .when(selected, |el| {
                el.bg(p.active)
                    .shadow(vec![p.subtle()])
                    .border_color(p.border)
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(marked, |el| el.border_color(p.accent))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, w, cx| this.tab_context(&context, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, w, cx| {
                    if !folder {
                        this.run(Op::Close(middle.clone()), w, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, e, w, cx| {
                if folder {
                    this.run(Op::ToggleFolder(id.clone()), w, cx);
                } else {
                    this.click_tab(&id, e, w, cx);
                }
            }));
        if folder {
            elem = elem
                .child(icon(if folded { "folder" } else { "folder-open" }, 16.).text_color(p.quiet))
                .child(ellipsis(label).font_weight(FontWeight::MEDIUM))
                .child(
                    icon(
                        if folded {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        13.,
                    )
                    .text_color(p.quiet)
                    .mr(px(3.)),
                );
        } else {
            elem = elem
                .when(self.menu.is_none() && self.editing.is_none(), |el| {
                    el.tooltip(hint(format!("{}\n{}", label, row.host)))
                })
                .child(self.icon_for(&row.id, Some(row), 16.))
                .child(ellipsis(label));
            if row.split
                && let Some(page) = self.pages.get(&row.id)
                && page.visible
                && self
                    .pages
                    .values()
                    .any(|other| other.visible && other.engine != page.engine)
            {
                elem = elem.child(
                    center()
                        .flex_none()
                        .rounded(px(5.))
                        .bg(p.hover)
                        .h(px(19.))
                        .px(px(5.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(10.))
                        .text_color(if page.engine == "Gecko" {
                            p.accent
                        } else {
                            p.sub
                        })
                        .child(engine_badge(
                            page.engine,
                            f32::from(self.prefs.sidebar_width) < 230. + nested * 14.,
                        )),
                );
            } else if row.split {
                elem = elem.child(
                    icon(if row.vertical { "rows-2" } else { "columns-2" }, 13.)
                        .text_color(p.quiet),
                );
            }
            elem =
                elem.child(
                    center()
                        .id("dismiss-tab")
                        .role(Role::Button)
                        .aria_label("Close tab")
                        .size(px(20.))
                        .rounded(px(6.))
                        .flex_none()
                        .text_color(p.quiet)
                        .hover(|s| s.bg(p.line).text_color(p.ink))
                        .when(!selected, |a| {
                            a.opacity(0.).group_hover(group, |s| s.opacity(1.))
                        })
                        .child(icon("x", 14.).text_color(p.sub))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.run(Op::Close(close.clone()), w, cx)
                        })),
                );
        }
        self.movable(elem, row, false, cx)
    }

    fn footer(&self, w: &Window, cx: &mut Cx) -> Div {
        let p = self.theme;
        let s = &self.sidebar;
        let mut row = hbox()
            .flex_none()
            .w_full()
            .h(px(39.))
            .pt(px(6.))
            .justify_between();
        let a = if self.prefs.right_side {
            "panel-right"
        } else {
            "panel-left"
        };
        row = row.child(self.tool(
            "toggle",
            a,
            if self.prefs.compact {
                "Dock sidebar"
            } else {
                "Hide sidebar"
            },
            Op::Compact,
            cx,
        ));
        let choices = self.open_spaces();
        let current = choices.iter().position(|v| self.is_current_space(v));
        let window = workspaces::icon_window(
            choices.len(),
            current.unwrap_or(0),
            self.prefs.sidebar_width,
            self.core.is_isolated(),
        );
        let mut spaces = hbox()
            .id("spaces-list")
            .role(Role::TabList)
            .aria_label("Spaces")
            .gap(px(2.));
        for (i, sp) in choices
            .into_iter()
            .enumerate()
            .skip(window.start)
            .take(window.len())
        {
            let space = sp.clone();
            let active = current == Some(i);
            let color = if active { tint(i, p.dark) } else { p.quiet };
            let button = center()
                .id(("space", i))
                .size(px(26.))
                .rounded(px(8.))
                .cursor_pointer()
                .role(Role::Tab)
                .aria_label(sp.label.clone())
                .aria_selected(active)
                .when(self.menu.is_none() && self.editing.is_none(), |el| {
                    el.tooltip(hint(sp.label.clone()))
                })
                .text_color(color)
                .when(active, |el| el.bg(p.field))
                .hover(|el| el.bg(p.hover))
                .child(icon(workspaces::symbol(&sp, i), 15.).text_color(color))
                .on_click(
                    cx.listener(move |this, _, w, cx| this.run(Op::Space(space.clone()), w, cx)),
                );
            // Dragging directly across a privacy boundary would bypass the
            // confirmed URL-only move. Only ordinary Spaces are drop targets.
            spaces = spaces.child(
                if !self.core.is_isolated() && sp.kind == SpaceKind::Ordinary {
                    self.destination(button, DropTarget::Space, sp.id, cx)
                } else {
                    button
                },
            );
        }
        row = row.child(spaces);
        let (glyph, status) = if s.connected && s.pending == 0 {
            ("cloud-check", rgb(0x49ad85))
        } else if s.connected {
            ("cloud-sync", p.accent)
        } else if s.paired {
            ("cloud-off", rgb(0xdb9451))
        } else {
            ("cloud", p.sub)
        };
        let sync = self
            .tool("sync", glyph, "Sync", Op::Menu(Panel::Sync), cx)
            .aria_label(format!("Sync, {}", s.status))
            .relative()
            .when(s.paired, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(5.))
                        .right(px(4.))
                        .rounded_full()
                        .size(px(7.))
                        .bg(status)
                        .border_1()
                        .border_color(p.bottom),
                )
            });
        let menu = if super::frame::captions(w) && !self.full {
            self.tool(
                "main-menu",
                "ellipsis",
                "Mellow Next menu",
                Op::Menu(Panel::App),
                cx,
            )
        } else {
            self.tool(
                "settings",
                "settings",
                "Settings",
                Op::Menu(Panel::Settings),
                cx,
            )
        };
        let controls = hbox().when(self.core.is_isolated(), |el| {
            el.child(self.tool("lock-space", "lock", "Lock Space", Op::Lock, cx))
        });
        row.child(controls.child(sync).child(menu)).on_scroll(
            cx.listener(|this, e: &ScrollEvent, w, cx| this.scroll_spaces(e, true, w, cx)),
        )
    }
    fn space_heading(&self, cx: &mut Cx) -> Div {
        let p = self.theme;
        let sid = self.sidebar.space_id.clone();
        let idx = self
            .sidebar
            .spaces
            .iter()
            .position(|s| s.id == sid)
            .unwrap_or(0);
        let heading_label = if self.core.is_protected() || self.sidebar.space_name.is_empty() {
            "Switch Space".to_owned()
        } else {
            format!("Switch Space · {}", self.sidebar.space_name)
        };
        hbox()
            .h(px(31.))
            .w_full()
            .flex_none()
            .pl(px(9.))
            .pr(px(2.))
            .mb(px(1.))
            .child(
                hbox()
                    .id("spaces")
                    .role(Role::Button)
                    .aria_label(heading_label)
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        icon(
                            if self.core.is_protected() {
                                "lock"
                            } else if self.core.is_isolated() {
                                "box"
                            } else {
                                space_icon(&self.sidebar.space_name, idx)
                            },
                            14.,
                        )
                        .text_color(tint(idx, p.dark)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(self.sidebar.space_name.clone()),
                    )
                    .child(icon("chevron-down", 12.).text_color(p.quiet))
                    .on_click(
                        cx.listener(|this, _, w, cx| this.run(Op::Menu(Panel::Spaces), w, cx)),
                    ),
            )
            .child(
                self.tool(
                    "new-folder",
                    "folder-plus",
                    "New folder",
                    Op::Sheet(Sheet::NewFolder),
                    cx,
                )
                .size(px(25.)),
            )
            .child(
                self.tool(
                    "space-menu",
                    "settings-2",
                    "Space settings",
                    Op::Menu(Panel::Space(sid)),
                    cx,
                )
                .size(px(25.)),
            )
    }
    fn new_tab_row(&self, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let new = hbox()
            .id("new-tab")
            .role(Role::Button)
            .aria_label("New tab")
            .w_full()
            .h(px(34.))
            .flex_none()
            .cursor_pointer()
            .gap(px(9.))
            .px(px(10.))
            .text_color(p.quiet)
            .rounded(px(8.))
            .hover(|s| s.bg(p.hover).text_color(p.ink))
            .child(icon("plus", 16.).text_color(p.sub))
            .child(ellipsis("New tab"))
            .child(caption(
                if cfg!(target_os = "macos") {
                    "⌘ T"
                } else {
                    "Ctrl T"
                },
                p.quiet,
            ))
            .on_click(cx.listener(|this, _, w, cx| this.run(Op::Sheet(Sheet::New), w, cx)));
        self.destination(new, DropTarget::Space, self.sidebar.space_id.clone(), cx)
    }
    fn detached_row(&self, id: &str, page: &Page, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let select = id.to_owned();
        let close = id.to_owned();
        hbox()
            .id(id.to_owned())
            .mt(px(4.))
            .gap(px(7.))
            .cursor_pointer()
            .h(px(34.))
            .px(px(7.))
            .when(self.active == id, |el| el.bg(p.field))
            .rounded(px(8.))
            .hover(|el| el.bg(p.hover))
            .text_color(if self.active == *id { p.ink } else { p.sub })
            .child(icon("hard-drive", 15.).text_color(p.sub))
            .child(ellipsis(page.document.title.clone()))
            .when_some(page.detached_address(), |el, url| {
                el.child(
                    self.tool(
                        "reopen-local",
                        "arrow-up-right",
                        "Reopen address in a new tab",
                        Op::ReopenAddress(id.into(), url.into()),
                        cx,
                    )
                    .size(px(21.)),
                )
            })
            .child(
                self.tool("close-local", "x", "Close local copy", Op::Close(close), cx)
                    .size(px(21.)),
            )
            .on_click(
                cx.listener(move |this, _, w, cx| this.run(Op::Select(select.clone()), w, cx)),
            )
    }
    fn mark_visible(&self) -> bool {
        self.checking_sidebar
            && (self.docked() || self.peek)
            && !self.sidebar.locked
            && self.linked.is_none()
            && self.preview.is_none()
            && self.gate.is_none()
            && self.editing.is_none()
            && self.menu.is_none()
            && self.question.is_none()
            && self.picker.is_none()
            && self.closing.is_none()
            && self.switcher.is_none()
            && self.transfer.is_none()
            && !self.importing
            && self.message.is_none()
    }

    fn timing_mark(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        if !self.checking_sidebar {
            return None;
        }
        let mark = self.core.sidebar_mark(self.sidebar.sequence)?;
        let p = self.theme;
        let mut row = hbox()
            .id("sidebar-timing")
            .relative()
            .h(px(28.))
            .flex_shrink_0()
            .px(px(9.))
            .gap(px(7.))
            .rounded(px(7.))
            .bg(p.field)
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(p.sub)
            .child(icon("cloud-sync", 14.).text_color(p.sub))
            .child(ellipsis(mark.label))
            .on_click(
                cx.listener(|this, _, w, cx| this.run(Op::Menu(Panel::SidebarTiming), w, cx)),
            );
        if let Some(ticket) = mark.ticket
            && self.mark_visible()
        {
            let entity = cx.weak_entity();
            let session = Arc::downgrade(&self.core);
            let revision = mark.revision;
            row = row.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let display = w.viewport_size();
                        if !w.is_visible()
                            || bounds.top() < px(0.)
                            || bounds.bottom() > display.height
                            || bounds.left() < px(0.)
                            || bounds.right() > display.width
                            || bounds.size.height < px(20.)
                        {
                            return;
                        }
                        w.on_next_frame(move |w, cx| {
                            if !w.is_visible() {
                                return;
                            }
                            let (Some(entity), Some(core)) = (entity.upgrade(), session.upgrade())
                            else {
                                return;
                            };
                            let browser = entity.read(cx);
                            if Arc::ptr_eq(&browser.core, &core)
                                && browser.mark_visible()
                                && browser.sidebar.sequence == revision
                            {
                                core.sidebar_drawn(revision, ticket);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        Some(row)
    }

    pub(super) fn sidebar(&mut self, w: &Window, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let width = f32::from(self.prefs.sidebar_width);
        let floating = !self.docked();
        let left = if self.prefs.right_side {
            f32::from(w.viewport_size().width) - width
        } else {
            0.
        };
        let mut rail = vbox()
            .absolute()
            .left(px(left))
            .top_0()
            .h_full()
            .w(px(width))
            .px(px(9.))
            .pt(px(7.))
            .pb(px(8.))
            .id("browser-sidebar")
            .on_scroll(
                cx.listener(|this, e: &ScrollEvent, w, cx| this.scroll_spaces(e, false, w, cx)),
            )
            .occlude()
            .role(Role::Navigation)
            .aria_label("Sidebar")
            .when(floating, |el| el.bg(p.bg()).shadow(vec![p.shadow()]))
            .child(self.top(w, cx));
        if self.sidebar.locked {
            return rail;
        }
        if self.docked()
            && let Some(indicator) = self.media_indicator(cx)
        {
            rail = rail.child(indicator);
        }
        if self.docked()
            && let Some(indicator) = self.typing_indicator(cx)
        {
            rail = rail.child(indicator);
        }
        if self.preview.is_some() {
            return rail.child(self.address(cx)).child(self.preview_rail(cx));
        }
        let url = self.address(cx).id("essentials-target");
        rail = rail.child(self.destination(url, DropTarget::Essentials, String::new(), cx));
        rail = rail.child(self.scrolling_tabs(cx));
        if let Some(card) = self.download_card(cx) {
            rail = rail.child(card);
        }
        if self.core.has_trial() {
            rail = rail.child(
                hbox()
                    .id("trial")
                    .h(px(32.))
                    .px(px(9.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(p.field)
                    .text_color(p.sub)
                    .text_size(px(12.))
                    .child(icon("cloud-sync", 15.).text_color(p.sub))
                    .child(ellipsis(if self.importing {
                        "Connecting…"
                    } else {
                        "Join sync test"
                    }))
                    .child(icon("chevron-right", 13.).text_color(p.sub))
                    .on_click(cx.listener(|this, _, w, cx| this.run(Op::Menu(Panel::Sync), w, cx))),
            );
        }
        if let Some(mark) = self.timing_mark(cx) {
            rail = rail.child(mark);
        }
        rail.child(self.footer(w, cx))
    }
}
