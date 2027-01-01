use super::*;

#[cfg(target_os = "linux")]
mod grips;
mod website;

// Tiling compositors own window placement. Leave the utility row to navigation.
pub(super) fn captions(w: &Window) -> bool {
    if !cfg!(target_os = "linux") {
        return cfg!(target_os = "windows");
    }
    if matches!(w.window_decorations(), Decorations::Server) {
        return false;
    }
    static SHOW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHOW.get_or_init(|| {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_lowercase();
        !["hyprland", "sway", "niri", "i3", "river", "bspwm"]
            .iter()
            .any(|name| desktop.contains(name))
    })
}
pub(super) fn toggle_maximized(w: &Window) {
    // The Windows GPUI zoom method only maximizes. Non-client mouse clicks
    // are handled by the platform, this path is for keyboard activation.
    #[cfg(target_os = "windows")]
    if w.is_maximized() {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync};
        if let Ok(handle) = HasWindowHandle::window_handle(w)
            && let RawWindowHandle::Win32(win) = handle.as_raw()
        {
            // SAFETY: GPUI owns the live top-level window for this callback.
            unsafe {
                ShowWindowAsync(win.hwnd.get() as _, SW_RESTORE);
            }
        }
        return;
    }
    w.zoom_window();
}

impl Browser {
    pub(super) fn docked(&self) -> bool {
        self.linked.is_some()
            || !self.presenting()
                && (self.preview.is_some()
                    || self.sidebar.locked
                    || !self.prefs.compact && !self.full)
    }
    fn motion(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Cx) {
        if self.closing.is_some()
            || self.gate.is_some()
            || self.transfer.is_some()
            || self.switcher.is_some()
        {
            return;
        }
        if let Some(scene) = &mut self.linked {
            if self.menu.is_none() {
                let before = scene.stopped();
                scene.motion(e.position);
                if scene.stopped() != before {
                    cx.notify();
                }
            }
            return;
        }
        let distance = if self.prefs.right_side {
            w.viewport_size().width - e.position.x
        } else {
            e.position.x
        };
        if let Some(resizing) = &mut self.resize {
            match resizing {
                Resize::Scrollbar(grab) => self.tab_list.drag_thumb(e.position.y, *grab),
                Resize::Sidebar => {
                    let max = (f32::from(w.viewport_size().width) - 320.).clamp(210., 400.);
                    self.prefs.sidebar_width = f32::from(distance).round().clamp(210., max) as u16;
                }
                Resize::Divider {
                    layout: original,
                    id,
                    percent,
                } => {
                    if let Some(r) = original.dividers.iter().find(|r| &r.id == id) {
                        *percent = layout::percent(self.content, r, e.position);
                        let mut layout = original.clone();
                        layout::preview(&mut layout, id, *percent);
                        self.layout = Some(layout);
                    }
                }
            }
            cx.notify();
            return;
        }
        if self.move_from_website(e, w, cx) {
            return;
        }
        if let Some((id, _, _)) = &self.mouse_page {
            if let Some(page) = self.pages.get_mut(id) {
                page.motion(e.position);
            }
            return;
        }
        if self.field.dragging {
            self.field_drag(e.position, w, cx);
        }
        if !self.presenting() && !self.docked() && self.editing.is_none() && self.menu.is_none() {
            if distance <= px(5.) && !self.peek {
                self.edge.get_or_insert_with(Instant::now);
            } else {
                self.edge = None;
            }
            if self.peek && distance > px(self.prefs.sidebar_width as f32 + 32.) {
                self.outlet.get_or_insert_with(Instant::now);
            } else {
                self.outlet = None;
            }
        }
    }
    fn release(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Cx) {
        if let Some(scene) = &mut self.linked {
            if e.button == MouseButton::Left {
                scene.release(e.position);
            }
            return;
        }
        self.field.dragging = false;
        if let Some((tab, button, _)) = self.mouse_page.take()
            && let Some(page) = self.pages.get_mut(&tab)
        {
            page.motion(e.position);
            page.action(Web::Click {
                button,
                down: false,
                count: e.click_count.clamp(1, 3) as u8,
                modifiers: keys::flags(e.modifiers),
            });
        }
        if let Some(resize) = self.resize.take() {
            match resize {
                Resize::Scrollbar(_) => self.tab_list.end_drag(),
                Resize::Sidebar => self.saved(),
                Resize::Divider {
                    layout,
                    id,
                    percent,
                } => {
                    if let Some(d) = layout.dividers.iter().find(|r| r.id == id)
                        && let Err(e) = self.core.set_divider(
                            layout.grid_id,
                            layout.revision,
                            id,
                            percent,
                            d.vertical,
                        )
                    {
                        self.tell(e.to_string());
                    }
                    self.update_side(cx);
                }
            }
        }
        cx.notify();
    }
    fn cover(&self, cx: &mut Cx) -> Div {
        let p = self.theme;
        vbox()
            .size_full()
            .justify_center()
            .items_center()
            .gap(px(16.))
            .child(icon("eye-off", 27.).text_color(p.quiet))
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Session hidden"),
            )
            .child(
                hbox()
                    .id("reveal")
                    .role(Role::Button)
                    .aria_label("Resume browsing")
                    .rounded(px(9.))
                    .bg(p.active)
                    .shadow(vec![p.subtle()])
                    .px(px(15.))
                    .h(px(36.))
                    .gap(px(7.))
                    .cursor_pointer()
                    .child(icon("lock-open", 14.).text_color(p.sub))
                    .child("Resume browsing")
                    .on_click(cx.listener(|this, _, w, cx| this.run(Op::Lock, w, cx))),
            )
    }
    fn title(&self) -> String {
        if self.core.is_protected() {
            return vault::TITLE.to_owned();
        }
        if let Some(question) = self.closing_question() {
            return format!("{question} · Mellow Next");
        }
        if self.sidebar.locked {
            return "Mellow Next".into();
        }
        if self.linked.is_some() {
            return "Compare engines · Mellow Next".into();
        }
        if self.preview.is_some() {
            return "Preview · Mellow Next".into();
        }
        if self.core.is_isolated() {
            return format!("{} · Isolated Space · Mellow Next", self.sidebar.space_name);
        }
        let label = self
            .row(&self.active)
            .map(|row| row.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Mellow Next");
        if label == "Mellow Next" {
            label.to_owned()
        } else {
            format!("{label} · Mellow Next")
        }
    }
}

impl Render for Browser {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let root = self.render_browser(w, cx);
        // GPUI paints the dragged tab title separately from the sidebar.
        // Never carry it onto the frame that replaces a locked Space.
        if std::mem::take(&mut self.cancel_drag) {
            cx.stop_active_drag(w);
        }
        #[cfg(target_os = "linux")]
        let root = self.window_grips(root, w, cx);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.drawn = true;
        }
        root
    }
}

impl Browser {
    fn render_browser(&mut self, w: &mut Window, cx: &mut Cx) -> Stateful<Div> {
        if let Some(preview) = &mut self.preview
            && std::mem::take(&mut preview.activate)
        {
            w.activate_window();
        }
        #[cfg(windows)]
        self.sync_windows_capture(w, cx);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.check_device_lock(cx);
        self.update_presentation(w);
        self.review_typing();
        self.review_composition(w);
        if self.page_preedit().is_some() {
            w.invalidate_character_coordinates();
        }
        let size = w.viewport_size();
        let title = self.title();
        if self.last_title != title {
            w.set_window_title(&title);
            self.last_title = title;
        }
        self.theme = Theme::from(&self.prefs.appearance, w.appearance());
        let p = self.theme;
        let width = self.prefs.sidebar_width;
        self.content = layout::canvas(size, width, self.prefs.right_side, self.docked(), self.full);
        let mut root = div()
            .id("mellow")
            .role(Role::Application)
            .aria_label("Mellow Next")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.bg())
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(p.ink)
            .when(cfg!(target_os = "windows"), |e| e.font_family("Segoe UI"))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keydown))
            .on_key_up(cx.listener(Self::keyup))
            .on_modifiers_changed(cx.listener(Self::switcher_modifiers))
            .on_mouse_move(cx.listener(Self::motion))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, w, cx| this.run(Op::Web(Web::Back), w, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, w, cx| this.run(Op::Web(Web::Forward), w, cx)),
            );
        if self.core.is_protected() {
            if !self.guard_frame(w, cx) {
                return root;
            }
            root = root.child(self.guard_input());
        }
        for b in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            root = root
                .on_mouse_up(b, cx.listener(Self::release))
                .on_mouse_up_out(b, cx.listener(Self::release));
        }
        if self.sidebar.locked {
            root = root.child(self.cover(cx));
        } else if self.linked.is_some() {
            return self.draw_comparison(root, w, cx);
        } else {
            root = self.draw_pages(root, w, cx);
        }
        if self.docked() || self.peek {
            // The opaque rail blocks the root hitbox. Track an active drag
            // inside it as well as over a page, including width reductions.
            root = root.child(self.sidebar(w, cx).on_mouse_move(cx.listener(Self::motion)));
            let x = if self.prefs.right_side {
                f32::from(size.width) - width as f32
            } else {
                width as f32
            };
            if !self.sidebar.locked && self.preview.is_none() {
                root = root.child(
                    div()
                        .id("sidebar-width")
                        .absolute()
                        .top_0()
                        .left(px(x - 4.))
                        .h_full()
                        .w(px(6.))
                        .occlude()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_move(cx.listener(Self::motion))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if e.click_count == 2 {
                                    this.prefs.sidebar_width = 232;
                                    this.saved();
                                    cx.notify();
                                } else {
                                    this.resize = Some(Resize::Sidebar);
                                }
                            }),
                        ),
                );
            }
        } else if !self.presenting() {
            root = root.child(
                div()
                    .id("peek-edge")
                    .absolute()
                    .h_full()
                    .top_0()
                    .w(px(5.))
                    .when(self.prefs.right_side, |e| e.right_0())
                    .when(!self.prefs.right_side, |e| e.left_0())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.peek = true;
                            this.edge = None;
                            cx.notify();
                        }),
                    ),
            );
        }
        if let Some(notice) = self.fullscreen_notice(cx) {
            root = root.child(notice);
        }
        if !self.docked()
            && let Some(indicator) = self.media_indicator(cx)
        {
            root = root.child(indicator);
        }
        if !self.docked()
            && let Some(indicator) = self.typing_indicator(cx)
        {
            root = root.child(indicator);
        }
        if let Some(dialog) = self.close_view(cx) {
            return root.child(dialog);
        }
        if let Some(note) = self.migration_view(cx) {
            return root.child(note);
        }
        self.sync_question();
        self.sync_picker();
        if let Some(card) = self.picker_view(cx) {
            root = root.child(card);
        }
        if let Some(dialog) = self.question_view(cx) {
            root = root.child(dialog);
        }
        if self.editing.is_some() {
            root = root.child(self.finder(w, cx));
        }
        if self.menu.is_some() {
            root = root.child(self.render_menu(w, cx));
        }
        if let Some(overlay) = self.switcher_view(w, cx) {
            root = root.child(overlay);
        }
        if let Some(gate) = &self.gate {
            return root.child(
                div()
                    .absolute()
                    .inset_0()
                    .id("password-layer")
                    .occlude()
                    .child(gate.view(self, cx)),
            );
        }
        if let Some(transfer) = &self.transfer {
            root = root.child(transfer.view(self, w, cx));
        }
        if self.importing {
            root = root.child(
                center()
                    .id("connecting")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x15192c50))
                    .child(popup_card(p).py(px(17.)).px(px(28.)).child("Connecting…")),
            );
        }
        if let Some((message, _)) = &self.message {
            root = root.child(
                center().absolute().bottom(px(27.)).w_full().child(
                    div()
                        .id("browser-notice")
                        .role(Role::Status)
                        .aria_label(message.clone())
                        .max_w(px(440.))
                        .px(px(15.))
                        .py(px(9.))
                        .bg(rgb(0x222633))
                        .text_color(rgb(0xfafaff))
                        .text_size(px(12.5))
                        .rounded(px(10.))
                        .shadow_md()
                        .child(message.clone()),
                ),
            );
        }
        root
    }
}
