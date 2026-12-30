use super::*;

pub(super) fn heading(p: Theme, glyph: &'static str, title: &'static str, detail: String) -> Div {
    hbox()
        .flex_none()
        .px(px(23.))
        .py(px(20.))
        .gap(px(14.))
        .child(
            center()
                .size(px(42.))
                .rounded(px(12.))
                .bg(p.field)
                .child(icon(glyph, 21.).text_color(p.accent)),
        )
        .child(
            vbox()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(ellipsis(detail).text_size(px(12.)).text_color(p.sub)),
        )
}

pub(super) fn key(
    p: Theme,
    id: &'static str,
    label: &'static str,
    action: &'static str,
    primary: bool,
    cx: &mut Cx,
) -> Stateful<Div> {
    center()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .rounded(px(8.))
        .h(px(33.))
        .px(px(15.))
        .gap(px(9.))
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .when(primary, |b| b.bg(p.accent).text_color(p.panel))
        .when(!primary, |b| b.bg(p.field).hover(|s| s.bg(p.hover)))
        .when(primary, |b| b.hover(|s| s.opacity(0.88)))
        .child(label)
        .when(primary, |b| {
            b.child(keycap(
                if id == "choose-source" {
                    "↵"
                } else if cfg!(target_os = "macos") {
                    "⌘ ↵"
                } else {
                    "Ctrl ↵"
                },
                p.panel,
            ))
        })
        .on_click(cx.listener(move |this, _, _, cx| this.transfer_key(action, primary, cx)))
}

fn add_open_tabs(p: Theme, cx: &mut Cx) -> Stateful<Div> {
    hbox()
        .id("zen-add-open-tabs")
        .role(Role::Button)
        .aria_label("Add open tabs from a Zen session file")
        .h(px(33.))
        .flex_none()
        .rounded(px(8.))
        .gap(px(7.))
        .px(px(9.))
        .cursor_pointer()
        .hover(|s| s.bg(p.hover))
        .child(icon("plus", 15.).text_color(p.sub))
        .child("Add open tabs…")
        .child(keycap(
            if cfg!(target_os = "macos") {
                "⌘ O"
            } else {
                "Ctrl O"
            },
            p.sub,
        ))
        .tooltip(hint(
            "Choose a copy of sessionstore.jsonlz4 from the same Zen profile.".to_owned(),
        ))
        .on_click(cx.listener(|this, _, _, cx| this.add_open_tabs(cx)))
}

pub(super) fn step(
    p: Theme,
    action: &'static str,
    glyph: &'static str,
    enabled: bool,
    cx: &mut Cx,
) -> Stateful<Div> {
    center()
        .id(action)
        .size(px(26.))
        .rounded(px(7.))
        .child(icon(glyph, 15.).text_color(p.sub))
        .when(!enabled, |b| b.opacity(0.32))
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .on_click(cx.listener(move |this, _, _, cx| this.transfer_key(action, false, cx)))
        })
}

pub(super) fn note(p: Theme, glyph: &'static str, label: impl Into<SharedString>) -> Div {
    hbox()
        .flex_none()
        .gap(px(10.))
        .items_start()
        .text_color(p.sub)
        .child(icon(glyph, 15.).mt(px(1.)).text_color(p.quiet))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .line_height(px(18.))
                .child(label.into()),
        )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Choices {
    Zen { can_add: bool },
    Protected,
    Local,
}

pub(super) fn picker(
    p: Theme,
    detail: String,
    choice: Choices,
    rows: Vec<(String, String)>,
    index: usize,
    max: f32,
    cx: &mut Cx,
) -> Div {
    let count = rows.len();
    let page = (index / PAGE) * PAGE;
    let destinations = choice == Choices::Protected;
    let (symbol, title) = match choice {
        Choices::Protected => ("lock", "Choose a protected Space"),
        Choices::Zen { .. } => ("layers", "Choose what to import"),
        Choices::Local => ("hard-drive", "Copy local tabs"),
    };
    let mut list = vbox()
        .id(("zen-choices", page))
        .px(px(20.))
        .gap(px(4.))
        .pb(px(16.))
        .max_h(px(max))
        .overflow_y_scroll();
    for (i, (label, sub)) in rows.into_iter().enumerate().skip(page).take(PAGE) {
        let focused = index == i;
        list = list.child(
            hbox()
                .id(("zen-source", i))
                .role(Role::Button)
                .aria_label(format!("{label} · {sub}"))
                .w_full()
                .h(px(53.))
                .flex_none()
                .rounded(px(9.))
                .gap(px(11.))
                .px(px(11.))
                .cursor_pointer()
                .when(focused, |row| row.bg(p.active))
                .when(!focused, |row| row.hover(|s| s.bg(p.hover)))
                .child(
                    icon(
                        if destinations && i + 1 == count {
                            "plus"
                        } else {
                            symbol
                        },
                        16.,
                    )
                    .text_color(if focused { p.accent } else { p.quiet }),
                )
                .child(
                    vbox()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(ellipsis(label.clone()).font_weight(FontWeight::MEDIUM))
                        .child(ellipsis(sub).text_size(px(12.)).text_color(p.sub)),
                )
                .child(icon("chevron-right", 15.).text_color(p.quiet))
                .tooltip(hint(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if choice == Choices::Local {
                        this.choose_local(i, cx);
                    } else {
                        this.choose_import(i, cx);
                    }
                })),
        );
    }
    if matches!(choice, Choices::Zen { can_add: true }) {
        list = list.child(add_open_tabs(p, cx));
    }
    popup_card(p)
        .w(px(512.))
        .child(heading(p, symbol, title, detail))
        .child(list)
        .child(
            hbox()
                .flex_none()
                .border_t_1()
                .border_color(p.line)
                .px(px(23.))
                .py(px(14.))
                .gap(px(8.))
                .when(count > PAGE, |bar| {
                    bar.child(step(p, "pageup", "chevron-up", page > 0, cx))
                        .child(caption(
                            format!("{}–{} / {count}", page + 1, (page + PAGE).min(count)),
                            p.sub,
                        ))
                        .child(step(p, "pagedown", "chevron-down", page + PAGE < count, cx))
                })
                .child(div().flex_1())
                .child(key(p, "cancel-selection", "Cancel", "escape", false, cx))
                .child(key(
                    p,
                    "choose-source",
                    if destinations { "Continue" } else { "Review" },
                    if choice == Choices::Local {
                        "choose"
                    } else {
                        "enter"
                    },
                    true,
                    cx,
                )),
        )
}

fn review(
    p: Theme,
    r: &ZenReport,
    can_add: bool,
    current: &HashSet<String>,
    index: usize,
    max: f32,
    cx: &mut Cx,
) -> Div {
    if !r.sources.is_empty() {
        let rows = r
            .sources
            .iter()
            .map(|source| (source.label.clone(), source.detail.clone()))
            .collect();
        return picker(
            p,
            format!(
                "Destination · {}",
                r.destination.as_deref().unwrap_or_default()
            ),
            Choices::Zen { can_add },
            rows,
            index,
            max,
            cx,
        );
    }
    let date = |value: Option<u64>| {
        value
            .and_then(|ms| i64::try_from(ms).ok())
            .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%-d %B %Y · %H:%M")
                    .to_string()
            })
    };
    let time = date(r.collected_ms).unwrap_or_else(|| "Zen session snapshot".into());
    let mut panel = popup_card(p).w(px(554.)).child(heading(
        p,
        "file-up",
        if r.can_import || (r.destination.is_none() && r.protected_note.is_some()) {
            "Import from Zen"
        } else {
            "Nothing new to import"
        },
        time,
    ));
    let mut body = vbox()
        .id("import-review")
        .overflow_y_scroll()
        .max_h(px(max))
        .px(px(24.))
        .gap(px(12.))
        .pb(px(14.));
    let mut metrics = hbox()
        .w_full()
        .flex_none()
        .rounded(px(11.))
        .py(px(13.))
        .bg(p.field);
    for (i, (k, n)) in [
        ("Spaces", r.spaces),
        ("Folders", r.folders),
        ("Tabs", r.tabs),
        ("Essentials", r.essentials),
        ("Splits", r.splits),
    ]
    .into_iter()
    .skip(usize::from(r.destination.is_some()))
    .enumerate()
    {
        metrics = metrics.child(
            vbox()
                .items_center()
                .flex_1()
                .gap(px(2.))
                .when(i > 0, |cell| cell.border_l_1().border_color(p.line))
                .child(
                    div()
                        .text_size(px(19.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(n.to_string()),
                )
                .child(caption(k, p.sub)),
        );
    }
    if let Some(target) = &r.destination {
        if let Some(source) = &r.source {
            body = body.child(note(p, "layers", format!("{source} → {target}")));
        } else {
            body = body.child(note(
                p,
                "layers",
                format!(
                    "This snapshot has no containers or locked Spaces you can import into {target}."
                ),
            ));
        }
    }
    body = body.child(metrics);
    if let Some(count) = r.open_tabs {
        let detail = match date(r.open_collected_ms) {
            Some(date) => format!("Session file · {count} new · {date}"),
            None => format!("Session file · {count} new"),
        };
        body = body.child(note(p, "file-up", detail));
    }
    if r.existing > 0 {
        body = body.child(note(
            p,
            "check",
            format!("Already imported or closed here · {}", r.existing),
        ));
    }
    if let Some(message) = &r.protected_note {
        body = body.child(note(p, "lock", message.clone()));
        if r.destination.is_none() {
            body = body
                .child(note(
                    p,
                    "layers",
                    "For containers, open an isolated Space and choose Import from Zen there.",
                ))
                .child(
                    hbox()
                        .id("protected-import")
                        .w_full()
                        .flex_none()
                        .h(px(38.))
                        .rounded(px(9.))
                        .bg(p.field)
                        .px(px(11.))
                        .gap(px(9.))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .child(icon("lock", 15.).text_color(p.sub))
                        .child(
                            ellipsis("Review in a protected Space…")
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(keycap(
                            if cfg!(target_os = "macos") {
                                "⌘ P"
                            } else {
                                "Ctrl P"
                            },
                            p.sub,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.protected_import(cx))),
                );
        }
    }
    if let Some(message) = &r.skipped_note {
        body = body.child(note(p, "circle-alert", message.clone()));
    }
    if r.only_pins && r.open_tabs.is_none() {
        body = body.child(note(p,"bookmark","The only new tabs were pinned in Zen. Zen may have saved ordinary tabs in a separate session file."));
    }
    if let Some(pin) = r.pins.get(index) {
        let n = r.pins.len();
        let latest = current.contains(&pin.tab);
        let mut options = vbox().flex_none().gap(px(4.)).child(
            hbox()
                .gap(px(5.))
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .child(if pin.essential {
                            "Address for this tile"
                        } else {
                            "Address for this pin"
                        }),
                )
                .child(caption(format!("{} / {n}", index + 1), p.quiet))
                .child(step(p, "left", "arrow-left", index > 0, cx))
                .child(step(p, "right", "arrow-right", index + 1 < n, cx)),
        );
        for (i, (label, url)) in [("Pinned", &pin.pinned_url), ("Current", &pin.current_url)]
            .into_iter()
            .enumerate()
        {
            let selected = latest == (i == 1);
            options = options.child(
                hbox()
                    .id(("pin-url", i))
                    .w_full()
                    .h(px(37.))
                    .gap(px(8.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if selected { p.accent } else { p.line })
                    .hover(|s| s.bg(p.hover))
                    .child(
                        icon(if selected { "circle-dot" } else { "circle" }, 15.)
                            .text_color(if selected { p.accent } else { p.quiet }),
                    )
                    .child(div().w(px(54.)).child(caption(label, p.sub)))
                    .child(ellipsis(url.clone()))
                    .tooltip(hint(url.clone()))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.choose_pin(index, i == 1, cx)),
                    ),
            );
        }
        if let Some((count, use_current)) = ordinary_pin_action(r, current) {
            let label = if use_current {
                format!("Use current addresses for {count} pins")
            } else {
                format!("Restore original addresses for {count} pins")
            };
            options = options.child(
                hbox()
                    .id("zen-pin-addresses")
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .h(px(30.))
                    .w_full()
                    .px(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(div().flex_1().text_color(p.accent).child(label))
                    .child(keycap(
                        if cfg!(target_os = "macos") {
                            "⌘ A"
                        } else {
                            "Ctrl A"
                        },
                        p.sub,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.transfer_key("a", true, cx))),
            );
        }
        body = body.child(options);
    }
    if r.can_import {
        body = body
            .child(note(
                p,
                if r.paired { "cloud" } else { "hard-drive" },
                if r.paired {
                    "Imported tabs sync to paired devices. Pages load when you select them."
                } else {
                    "Imported tabs stay on this device. Pages load when you select them."
                },
            ))
            .child(note(
                p,
                "history",
                "Importing saves your current sidebar as the recovery copy and replaces any earlier copy. Use synthetic data only.",
            ));
    }
    panel = panel.child(body);
    panel.child(
        hbox()
            .flex_none()
            .border_t_1()
            .border_color(p.line)
            .px(px(23.))
            .py(px(15.))
            .gap(px(9.))
            .justify_end()
            .when(can_add, |bar| {
                bar.child(add_open_tabs(p, cx)).child(div().flex_1())
            })
            .child(key(
                p,
                "cancel-import",
                if r.can_import { "Cancel" } else { "Done" },
                "escape",
                false,
                cx,
            ))
            .when(r.can_import, |bar| {
                bar.child(key(p, "accept-import", "Import", "enter", true, cx))
            }),
    )
}

fn backup(p: Theme, saved: &Sidebar, offset: usize, deleting: bool, max: f32, cx: &mut Cx) -> Div {
    let mut panel = popup_card(p).w(px(554.)).child(heading(
        p,
        "history",
        "Sidebar before import",
        "Recovery copy · Only on this device".into(),
    ));
    let mut body = vbox()
        .id("copy-contents")
        .max_h(px(max))
        .overflow_y_scroll()
        .px(px(23.))
        .pb(px(16.))
        .gap(px(6.));
    let n = saved.spaces.len();
    let count = saved.rows.len() + saved.essentials.len();
    if deleting {
        body=body.child(note(p,"triangle-alert","Delete the recovery copy from this device? Your current tabs and Spaces will stay as they are."));
    } else {
        body = body.child(
            hbox()
                .flex_none()
                .gap(px(5.))
                .pb(px(6.))
                .child(step(p, "left", "arrow-left", n > 1, cx))
                .child(
                    ellipsis(saved.space_name.clone())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_center(),
                )
                .child(step(p, "right", "arrow-right", n > 1, cx)),
        );
        if count == 0 {
            body = body.child(note(p, "folder-open", "This Space was empty."));
        }
        for (i, row) in saved
            .essentials
            .iter()
            .chain(&saved.rows)
            .enumerate()
            .skip(offset)
            .take(PAGE)
        {
            let id = row.id.clone();
            let symbol = if row.folder {
                "folder"
            } else if i < saved.essentials.len() {
                "star"
            } else {
                "globe"
            };
            body = body.child(
                hbox()
                    .id(("before", i))
                    .h(px(43.))
                    .w_full()
                    .flex_none()
                    .gap(px(10.))
                    .pl(px(10. + 12. * row.depth.min(12) as f32))
                    .pr(px(10.))
                    .rounded(px(8.))
                    .child(icon(symbol, 15.).text_color(p.sub))
                    .child(
                        vbox()
                            .flex_1()
                            .min_w_0()
                            .child(ellipsis(row.title.clone()))
                            .when(!row.folder, |b| {
                                b.child(
                                    ellipsis(row.url.clone())
                                        .text_color(p.quiet)
                                        .text_size(px(11.5)),
                                )
                            }),
                    )
                    .when(!row.folder, |b| {
                        b.cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .child(icon("arrow-up-right", 15.).text_color(p.sub))
                            .tooltip(hint("Open a new tab in the current Space"))
                            .on_click(cx.listener(move |this, _, _, cx| this.copy_tab(&id, cx)))
                    }),
            );
        }
    }
    panel = panel.child(body);
    panel.child(
        hbox()
            .flex_none()
            .border_t_1()
            .border_color(p.line)
            .px(px(22.))
            .py(px(15.))
            .gap(px(6.))
            .when(deleting, |bar| bar.child(div().flex_1()))
            .child(
                hbox()
                    .id(if deleting {
                        "confirm-delete-copy"
                    } else {
                        "delete-copy"
                    })
                    .px(px(7.))
                    .gap(px(8.))
                    .rounded(px(7.))
                    .h(px(32.))
                    .cursor_pointer()
                    .text_color(p.danger)
                    .hover(|s| s.bg(p.hover))
                    .child(icon("trash-2", 15.).text_color(p.danger))
                    .child(if deleting {
                        "Delete permanently"
                    } else {
                        "Delete copy…"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.delete_copy(cx))),
            )
            .when(!deleting, |bar| bar.child(div().flex_1()))
            .when(count > PAGE && !deleting, |bar| {
                bar.child(caption(
                    format!("{}–{} / {count}", offset + 1, (offset + PAGE).min(count)),
                    p.sub,
                ))
                .child(step(p, "pageup", "chevron-up", offset > 0, cx))
                .child(step(
                    p,
                    "pagedown",
                    "chevron-down",
                    offset + PAGE < count,
                    cx,
                ))
            })
            .child(key(
                p,
                "close-copy",
                if deleting { "Cancel" } else { "Done" },
                "escape",
                false,
                cx,
            )),
    )
}

impl Transfer {
    pub(in crate::browser) fn view(
        &self,
        browser: &Browser,
        w: &Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = browser.theme;
        let max = (f32::from(w.viewport_size().height) - 188.).max(125.);
        let content = match self {
            Self::Local(copy) => copy.view(p, max, cx),
            Self::Busy(message, _) => popup_card(p).px(px(28.)).py(px(17.)).child(*message),
            Self::Destinations { entries, index, .. } => {
                let mut rows: Vec<_> = entries
                    .iter()
                    .map(|entry| {
                        (
                            entry.label.clone(),
                            "Unlock to review the snapshot".to_string(),
                        )
                    })
                    .collect();
                rows.push((
                    "New protected Space".into(),
                    "Create a password before you review the snapshot".into(),
                ));
                picker(
                    p,
                    "Only the selected Space can receive this import.".into(),
                    Choices::Protected,
                    rows,
                    *index,
                    max,
                    cx,
                )
            }
            Self::Review {
                adding: Some(_), ..
            } => popup_card(p)
                .px(px(28.))
                .py(px(17.))
                .child("Reading open tabs…"),
            Self::Review {
                report,
                current,
                index,
                files,
                ..
            } => review(p, report, files.len() == 1, current, *index, max, cx),
            Self::Backup {
                saved,
                offset,
                deleting,
            } => backup(p, saved, *offset, *deleting, max, cx),
        };
        center()
            .id("transfer")
            .role(Role::Dialog)
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x15192c66))
            .text_size(px(13.))
            .child(content)
    }
}
