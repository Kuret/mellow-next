use super::*;
use crate::browser::downloads::size;

impl Browser {
    pub(in crate::browser) fn picker_view(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let picker = self.picker.as_ref()?;
        let (ticket, request) = self.page()?.pending_upload()?;
        if ticket != picker.ticket {
            return None;
        }
        let p = self.theme;
        let width = (f32::from(self.content.size.width) - 32.).clamp(210., 448.);
        let height = (f32::from(self.content.size.height) - 266.).clamp(42., 202.);
        let multiple = request.multiple;
        let (summary, action) = match &picker.stage {
            Stage::Requested => (
                if multiple {
                    "Choose files to review"
                } else {
                    "Choose a file to review"
                }
                .to_owned(),
                Some(if multiple {
                    "Choose files…"
                } else {
                    "Choose file…"
                }),
            ),
            Stage::Choosing => ("Waiting for your selection…".to_owned(), None),
            Stage::Review(files) => {
                let count = files.entries().len();
                let subject = if count == 1 { "file" } else { "files" };
                (
                    format!("{count} {subject} · {}", size(files.bytes())),
                    Some(if count == 1 {
                        "Share file"
                    } else {
                        "Share files"
                    }),
                )
            }
            Stage::Preparing(1) => ("Preparing a temporary copy…".to_owned(), None),
            Stage::Preparing(_) => ("Preparing temporary copies…".to_owned(), None),
        };
        let mut card = popup_card(p)
            .id("website-files")
            .role(Role::Dialog)
            .aria_label(format!(
                "File request on the tab showing {}",
                request.origin
            ))
            .occlude()
            .w(px(width))
            .p(px(18.))
            .gap(px(14.))
            .child(
                hbox()
                    .gap(px(10.))
                    .child(
                        center()
                            .size(px(38.))
                            .rounded(px(11.))
                            .flex_none()
                            .bg(p.field)
                            .child(icon("file-up", 18.).text_color(p.accent)),
                    )
                    .child(
                        vbox()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(caption("File request", p.accent))
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(request.origin.clone()),
                            ),
                    ),
            )
            .child(div().h(px(1.)).bg(p.line))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(summary),
            );
        if let Stage::Review(files) = &picker.stage {
            let rows = files.entries().enumerate().map(|(i, (name, bytes))| {
                hbox()
                    .id(("picked-file", i))
                    .w_full()
                    .gap(px(10.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .whitespace_normal()
                            .child(name.to_owned()),
                    )
                    .child(caption(size(bytes), p.sub).flex_none())
                    .tooltip(hint(name.to_owned()))
            });
            card = card.child(
                vbox()
                    .id(("upload-list", ticket))
                    .max_h(px(height))
                    .overflow_y_scroll()
                    .bg(p.field)
                    .rounded(px(9.))
                    .px(px(11.))
                    .py(px(4.))
                    .children(rows),
            );
        }
        let note = if matches!(picker.stage, Stage::Review(_) | Stage::Preparing(_)) {
            "This page or a site embedded in it can read and keep a copy of your selection."
        } else if multiple {
            "Choose up to 16 files. You can check the names and sizes before sharing."
        } else {
            "You can check the file name and size before sharing."
        };
        card = card.child(
            div()
                .whitespace_normal()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(p.sub)
                .child(note),
        );
        let mut buttons = hbox().w_full().justify_end().gap(px(6.));
        for (primary, name) in [(false, Some("Cancel")), (true, action)] {
            let Some(name) = name else {
                continue;
            };
            let button = center()
                .id(name)
                .role(Role::Button)
                .aria_label(name)
                .px(px(14.))
                .h(px(33.))
                .rounded(px(8.))
                .bg(if primary { p.accent } else { p.field })
                .text_color(if primary { p.panel } else { p.ink })
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(|b| b.opacity(0.85))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if this.picking(ticket) {
                        if primary {
                            this.picker_primary(ticket, w, cx);
                        } else {
                            this.cancel_picker();
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                }))
                .child(name);
            buttons = buttons.child(
                div()
                    .rounded(px(11.))
                    .border_1()
                    .border_color(if picker.primary == primary {
                        p.accent
                    } else {
                        rgba(0)
                    })
                    .p(px(2.))
                    .child(button),
            );
        }
        Some(
            place(self.content)
                .id("file-selection-layer")
                .flex()
                .justify_center()
                .items_center()
                .occlude()
                .rounded(px(11.))
                .bg(rgba(0x0d102352))
                .child(card.child(buttons)),
        )
    }
}
