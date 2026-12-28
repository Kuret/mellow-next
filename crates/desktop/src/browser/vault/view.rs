use super::*;

impl Gate {
    pub(super) fn secret_field(
        &self,
        browser: &Browser,
        prompt: &'static str,
        busy: bool,
        cx: &mut Cx,
    ) -> impl IntoElement + use<> {
        let p = browser.theme;
        let pass = self.password.read(cx);
        let mask = pass.mask();
        let error = pass.error.clone();
        let selected = pass.selected();
        let focus = browser.focus.clone();
        let entity = self.password.clone();
        hbox()
            .id("space-password")
            .role(Role::PasswordInput)
            .aria_label(prompt)
            .w_full()
            .h(px(43.))
            .px(px(11.))
            .rounded(px(9.))
            .bg(p.field)
            .border_1()
            .border_color(if error.is_some() { p.danger } else { p.accent })
            .relative()
            .overflow_hidden()
            .text_size(px(14.))
            .child(div().when(selected, |d| d.bg(p.hover)).child(mask.clone()))
            .when(!busy, |el| {
                el.child(div().w(px(1.5)).h(px(17.)).bg(p.accent))
                    .when(mask.is_empty(), |d| {
                        d.child(div().text_color(p.quiet).child(prompt))
                    })
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, _, w, cx| {
                                w.handle_input(&focus, ElementInputHandler::new(b, entity), cx)
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
            })
    }

    pub(in super::super) fn view(&self, browser: &Browser, cx: &mut Cx) -> Div {
        let p = browser.theme;
        if let Some(link) = &self.link {
            return link.view(self, browser, cx);
        }
        let busy = self.ticket.is_some();
        let confirm = self.entry.is_none() && (self.first.is_some() || busy);
        let (heading, detail, prompt, action) = if let Some(entry) = &self.entry {
            (
                format!("Unlock {}", entry.label),
                if self.incoming.is_some() {
                    "Unlocking closes Preview. Choose this Space or one of its folders to keep the address."
                } else {
                    "If no tab from this Space is visible for five minutes, it locks. Leaving Mellow Next can lock it sooner. Locking discards unsaved edits."
                },
                "Password",
                "Unlock",
            )
        } else if confirm {
            (
                "Confirm password".into(),
                "Enter the same password again. You’ll need it on each device. If you forget it, the Space can’t be unlocked.",
                "Repeat password",
                "Create Space",
            )
        } else {
            (
                "Set password".into(),
                "Use a unique test password of 15 to 256 characters. There’s no password reset. The password protects this Space’s records in Mellow Next. Your device protects saved site data.",
                "New password",
                "Continue",
            )
        };
        let input = self.secret_field(browser, prompt, busy, cx);
        let error = self.password.read(cx).error.clone();
        let buttons = hbox()
            .w_full()
            .justify_end()
            .gap(px(7.))
            .child(
                center()
                    .id("cancel-password")
                    .role(Role::Button)
                    .aria_label("Cancel")
                    .rounded(px(8.))
                    .h(px(34.))
                    .px(px(14.))
                    .text_color(p.sub)
                    .cursor_pointer()
                    .hover(|el| el.bg(p.hover))
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_gate(cx))),
            )
            .child(
                center()
                    .id("submit-password")
                    .role(Role::Button)
                    .aria_label(action)
                    .h(px(34.))
                    .px(px(16.))
                    .rounded(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(p.accent)
                    .text_color(p.panel)
                    .when(!busy, |el| {
                        el.cursor_pointer()
                            .hover(|e| e.opacity(0.9))
                            .on_click(cx.listener(|this, _, w, cx| this.submit_gate(w, cx)))
                    })
                    .child(if busy { "Working…" } else { action }),
            );
        center().absolute().inset_0().bg(rgba(0x12152662)).child(
            popup_card(p)
                .id("unlock-card").role(Role::Dialog).aria_label(heading.clone())
                .w(px(406.)).max_h(relative(0.94)).overflow_y_scroll().p(px(22.)).gap(px(15.))
                .child(hbox().gap(px(10.)).child(icon("lock",19.).text_color(p.accent))
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(heading)))
                .child(div().w_full().text_color(p.sub).line_height(px(19.)).child(detail))
                .child(input)
                .when(confirm, |el| el.child(
                    vbox().w_full().flex_none().gap(px(6.))
                        .child(hbox().id("save-protected-sites")
                            .role(Role::CheckBox)
                            .aria_label("Keep site data after locking")
                            .aria_toggled(self.remember_sites.into())
                            .w_full().h(px(30.)).px(px(6.)).gap(px(7.)).rounded(px(7.))
                            .bg(p.field)
                            .child(icon(if self.remember_sites { "check" } else { "square" }, 15.)
                                .text_color(if self.remember_sites { p.accent } else { p.sub }))
                            .child(ellipsis("Keep site data after locking"))
                            .child(caption(if cfg!(target_os = "macos") { "⌘ S" } else { "Ctrl S" }, p.sub))
                            .when(!busy, |el| el.cursor_pointer().hover(|el| el.bg(p.hover))
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_site_storage(cx)))))
                        .child(div().w_full().text_size(px(12.)).text_color(p.sub)
                            .child("Applies only on this device. The Space password doesn’t encrypt saved site data."))
                ))
                .when_some(error, |el,e| el.child(div().text_color(p.danger).child(e)))
                .when(self.entry.is_none(), |el|el.child(div().w_full().text_size(px(12.)).text_color(p.sub).child(
                        "If no tab from this Space is visible for five minutes, it locks. Leaving Mellow Next can lock it sooner. Locking discards unsaved edits.")))
                .child(buttons))
    }
}
