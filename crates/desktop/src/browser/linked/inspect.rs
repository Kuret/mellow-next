//! Local still frames replace the live hit areas for the duration of a
//! review. The reference can change independently of the input leader.
use super::*;
use mellow_desktop::page::comparison::Inspection;

fn amount(changed: u32, total: u32) -> String {
    if changed == 0 {
        return "No differences".into();
    }
    let fraction = 100. * f64::from(changed) / f64::from(total);
    if fraction < 0.01 {
        "<0.01% different".into()
    } else {
        format!("{fraction:.2}% different")
    }
}

impl Browser {
    fn inspection_sidebar(
        &self,
        scene: &Comparison,
        view: &Inspection,
        w: &Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        let mut content = vbox()
            .w_full()
            .gap(px(5.))
            .child(
                hbox()
                    .px(px(9.))
                    .h(px(32.))
                    .gap(px(8.))
                    .flex_none()
                    .child(icon("layers", 16.).text_color(p.accent))
                    .child(ellipsis("Compare pixels").font_weight(FontWeight::SEMIBOLD)),
            )
            .child(
                div()
                    .px(px(10.))
                    .pb(px(6.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(p.sub)
                    .child("Choose a reference frame. The live pages keep running."),
            );
        for (i, pane) in scene.panes.iter().enumerate() {
            let reference = i == view.reference();
            let status = view.counts(i).map_or_else(
                || "Reference".into(),
                |(changed, total)| amount(changed, total),
            );
            let title = format!("{} · {status}", pane.engine);
            let mut row = vbox()
                .id(("reference", i))
                .w_full()
                .flex_none()
                .px(px(10.))
                .py(px(8.))
                .gap(px(2.))
                .rounded(px(9.))
                .role(Role::Button)
                .aria_label(title)
                .child(
                    hbox()
                        .gap(px(7.))
                        .child(ellipsis(pane.engine).font_weight(FontWeight::MEDIUM))
                        .when(reference, |el| {
                            el.child(icon("check", 14.).text_color(p.accent))
                        }),
                )
                .child(caption(status, if reference { p.accent } else { p.sub }));
            if reference {
                row = row.bg(p.active);
            } else {
                row = row
                    .cursor_pointer()
                    .hover(move |el| el.bg(p.hover))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.run(Op::Linked(Control::Reference(i)), w, cx)
                    }));
            }
            content = content.child(row);
        }
        let hint = if view.originals() {
            "Showing the original frames without highlights."
        } else if view.exact() {
            "Orange marks every pixel that differs, including subtle color shifts."
        } else {
            "Orange marks pixels that differ by at least 16 out of 255 in any channel."
        };
        content = content
            .child(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(p.sub)
                    .child(hint),
            )
            .child(self.comparison_button(
                if view.originals() { "layers" } else { "image" },
                if view.originals() {
                    "Show highlights"
                } else {
                    "Show originals"
                },
                Control::Originals,
                cx,
            ))
            .child(self.comparison_button(
                "list-filter",
                if view.exact() {
                    "Ignore small changes"
                } else {
                    "Include small changes"
                },
                Control::Tolerance,
                cx,
            ))
            .child(
                self.comparison_button("arrow-left", "Back to live pages", Control::Live, cx)
                    .bg(p.field),
            );
        self.comparison_rail(content, w, cx)
    }

    pub(super) fn inspection_view(
        &self,
        mut root: Stateful<Div>,
        scene: &Comparison,
        view: &Inspection,
        w: &Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        for (i, pane) in scene.panes.iter().enumerate() {
            let reference = i == view.reference();
            let label = if let Some((changed, total)) = view.counts(i) {
                format!("{} · {changed} of {total} pixels differ", pane.engine)
            } else {
                format!("{} · Reference", pane.engine)
            };
            let radius = px(if self.full { 0. } else { 10. });
            root = root.child(
                place(pane.bounds)
                    .id(("snapshot", i))
                    .occlude()
                    .role(Role::Image)
                    .aria_label(label.clone())
                    .rounded(radius)
                    .overflow_hidden()
                    .bg(p.canvas)
                    .child(
                        img(view.frame(i))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .rounded(radius),
                    )
                    .when(reference, |el| {
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .size_full()
                                .rounded(radius)
                                .border_1()
                                .border_color(p.accent),
                        )
                    }),
            );
            if let Some(bounds) = pane.caption {
                let dimensions = view
                    .viewport(i)
                    .map(|(width, height)| format!("{width} × {height}"));
                root = root.child(
                    place(bounds)
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .gap(px(6.))
                        .text_size(px(11.))
                        .overflow_hidden()
                        .child(ellipsis(label).font_weight(FontWeight::MEDIUM))
                        .when_some(
                            dimensions.filter(|_| bounds.size.width >= px(328.)),
                            |el, size| el.child(caption(size, p.sub).flex_none()),
                        ),
                );
            }
        }
        root.child(self.inspection_sidebar(scene, view, w, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::amount;
    #[test]
    fn small_differences_do_not_round_down_to_an_exact_match() {
        assert_eq!(amount(0, 100000), "No differences");
        assert_eq!(amount(1, 100000), "<0.01% different");
        assert_eq!(amount(3142, 10000), "31.42% different");
    }
}
