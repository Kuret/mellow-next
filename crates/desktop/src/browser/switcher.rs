//! Ctrl+Tab changes only a local highlight. The page is selected once,
//! when Control is released. Titles and icons use already available data.
use super::*;
use mellow_desktop::switcher::Cycle;

pub(super) struct Switcher {
    cycle: Cycle,
    started: Instant,
    shown: bool,
}

impl Browser {
    fn switchable(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.sidebar
            .essentials
            .iter()
            .chain(&self.sidebar.rows)
            .filter(|row| !row.folder && !row.url.is_empty())
            .map(|row| (row.id.as_str(), Some(row.navigation_id.as_str())))
            .chain(
                self.recovered()
                    .into_iter()
                    .map(|(id, _)| (id.as_str(), None)),
            )
    }

    pub(super) fn refresh_switcher(&mut self) {
        if let Some(mut held) = self.switcher.take()
            && held.cycle.refresh(&self.active, self.switchable())
        {
            self.switcher = Some(held);
        }
    }

    pub(super) fn reveal_switcher(&mut self) -> bool {
        if let Some(held) = self.switcher.as_mut()
            && !held.shown
            && held.started.elapsed() >= Duration::from_millis(135)
        {
            held.shown = true;
            return true;
        }
        false
    }

    pub(super) fn switcher_key(&mut self, k: &Keystroke, cx: &mut Cx) -> bool {
        let tab =
            k.key == "tab" && k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform;
        if let Some(held) = self.switcher.as_mut() {
            match k.key.as_str() {
                _ if tab => held.cycle.advance(k.modifiers.shift),
                "down" | "right" => held.cycle.advance(false),
                "up" | "left" => held.cycle.advance(true),
                "enter" | "return" => self.finish_switcher(cx),
                _ => self.switcher = None,
            }
            cx.notify();
            return true;
        }
        if !tab {
            return false;
        }
        if self.preview.is_some() || self.resize.is_some() || self.mouse_page.is_some() {
            return true;
        }
        let cycle = self
            .recents
            .begin(self.switchable(), &self.active, k.modifiers.shift);
        if let Some(cycle) = cycle {
            if matches!(self.editing, Some(Sheet::Find)) {
                self.web(Web::Find {
                    text: String::new(),
                    forward: true,
                    next: false,
                });
            }
            self.dismiss();
            self.peek = false;
            self.edge = None;
            self.switcher = Some(Switcher {
                cycle,
                started: Instant::now(),
                shown: false,
            });
            cx.notify();
        }
        true
    }

    pub(super) fn switcher_modifiers(
        &mut self,
        e: &ModifiersChangedEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.switcher.is_none() {
            return;
        }
        if !w.is_window_active() || e.alt || e.platform {
            self.switcher = None;
            cx.notify();
        } else if !e.control {
            self.finish_switcher(cx);
        }
    }

    fn finish_switcher(&mut self, cx: &mut Cx) {
        // A remote close or navigation can land between the last frame
        // and the key release. Reconcile before resolving the target.
        if self.core.revision() != self.revision {
            self.update_side(cx);
        }
        if let Some(held) = self.switcher.take()
            && let Some(id) = held.cycle.highlighted()
        {
            self.select(id.to_owned(), cx);
        }
        cx.notify();
    }

    pub(super) fn switcher_view(&self, w: &Window, cx: &mut Cx) -> Option<AnyElement> {
        let held = self.switcher.as_ref()?;
        let p = self.theme;
        let outside = |this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Cx| {
            this.switcher = None;
            cx.stop_propagation();
            cx.notify();
        };
        let shade = center()
            .id("tab-switcher-layer")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(outside));
        if !held.shown {
            return Some(shade.into_any_element());
        }
        let size = w.viewport_size();
        let limit = ((f32::from(size.height) - 130.) / 51.)
            .floor()
            .clamp(2., 7.) as usize;
        let (index, count) = held.cycle.position();
        let announced = self.announces_choice();
        let panel = popup_card(p)
            .id("tab-switcher")
            .role(Role::Dialog)
            .aria_label("Tab switcher")
            .occlude()
            .w(px((f32::from(size.width) - 44.).min(472.)))
            .p(px(8.))
            .gap(px(1.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                hbox()
                    .h(px(32.))
                    .px(px(11.))
                    .gap(px(8.))
                    .text_color(p.sub)
                    .child(icon("layers", 15.).text_color(p.accent))
                    .child(
                        ellipsis(self.sidebar.space_name.clone()).font_weight(FontWeight::MEDIUM),
                    )
                    .child(caption(format!("{} / {}", index + 1, count), p.quiet)),
            )
            .children(held.cycle.visible(limit).map(|(position, id)| {
                let active = position == index;
                let page = self.pages.get(id);
                let (title, host) = match self.row(id) {
                    Some(row) => (row.title.clone(), row.host.clone()),
                    None => (
                        page.map(|page| page.document.title.clone())
                            .unwrap_or_default(),
                        "Recovered on this device".into(),
                    ),
                };
                let selected = if active { p.ink } else { p.sub };
                let description = if active {
                    format!("Selected, {title}, {host}")
                } else {
                    format!("{title}, {host}")
                };
                let tab = id.to_owned();
                hbox()
                    .id(SharedString::from(format!("switch-tab-{id}")))
                    .role(Role::Button)
                    .aria_label(description)
                    .when(active && announced, |el| el.aria_active_descendant())
                    .h(px(50.))
                    .px(px(12.))
                    .gap(px(12.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .text_color(selected)
                    .when(active, |el| {
                        el.bg(p.active).border_1().border_color(p.border)
                    })
                    .when(!active, |el| el.hover(|el| el.bg(p.hover)))
                    .child(self.site_icon(id, 22.))
                    .child(
                        vbox()
                            .flex_1()
                            .min_w_0()
                            .child(ellipsis(title).font_weight(FontWeight::MEDIUM))
                            .child(ellipsis(host).text_size(px(11.5)).text_color(p.quiet)),
                    )
                    .when_some(page, |el, page| el.child(caption(page.engine, p.quiet)))
                    .when(active, |el| {
                        el.child(icon("corner-down-left", 15.).text_color(p.accent))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.core.revision() != this.revision {
                            this.update_side(cx);
                        }
                        if let Some(held) = this.switcher.take()
                            && held.cycle.includes(&tab)
                            && this.active != tab
                        {
                            this.select(tab.clone(), cx);
                        }
                        cx.notify();
                    }))
            }))
            .child(
                hbox()
                    .h(px(33.))
                    .px(px(10.))
                    .pt(px(6.))
                    .gap(px(5.))
                    .text_size(px(11.5))
                    .text_color(p.sub)
                    .child("Release")
                    .child(keycap("Ctrl", p.sub))
                    .child("to switch tabs")
                    .child(div().flex_1())
                    .child(keycap("Esc", p.sub))
                    .child("Cancel"),
            );
        Some(
            shade
                .bg(rgba(if p.dark { 0x090c194d } else { 0x1013243d }))
                .child(panel)
                .into_any_element(),
        )
    }
}
