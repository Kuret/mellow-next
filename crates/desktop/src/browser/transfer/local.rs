//! The chooser may discard ineligible rows, so retain the original index.
//! Neither keyboard navigation nor showing an address starts the copy.
use super::{view::*, *};
use mellow_session::{LocalGroup, LocalIndex, LocalItem, LocalReview};

pub(in crate::browser) enum Copy {
    Choices {
        ticket: String,
        groups: Vec<(u32, LocalGroup)>,
        index: usize,
    },
    Review {
        data: Box<LocalReview>,
        offset: usize,
    },
}

impl Copy {
    fn new(index: LocalIndex) -> Self {
        Self::Choices {
            ticket: index.ticket,
            groups: index
                .groups
                .into_iter()
                .enumerate()
                .filter(|(_, group)| group.tabs > 0 || group.folders > 0)
                .map(|(i, group)| (i as u32, group))
                .collect(),
            index: 0,
        }
    }

    pub(super) fn ticket(self) -> String {
        match self {
            Self::Choices { ticket, .. } => ticket,
            Self::Review { data, .. } => data.ticket,
        }
    }

    pub(super) fn view(&self, p: Theme, max: f32, cx: &mut Cx) -> Div {
        match self {
            Self::Choices { groups, .. } if groups.is_empty() => popup_card(p)
                .w(px(512.))
                .child(heading(
                    p,
                    "hard-drive",
                    "No new local tabs or folders",
                    "You can copy ordinary Spaces and Essentials.".into(),
                ))
                .child(vbox().px(px(23.)).child(note(
                    p,
                    "info",
                    "Items you already copied stay as they are, even if you closed them in sync.",
                )))
                .child(hbox().justify_end().p(px(20.)).child(key(
                    p,
                    "finish-copy",
                    "Done",
                    "escape",
                    false,
                    cx,
                ))),
            Self::Choices { groups, index, .. } => picker(
                p,
                "Choose a Space or Essentials to review. Originals stay on this device.".into(),
                Choices::Local,
                groups
                    .iter()
                    .map(|(_, g)| (g.name.clone(), counts(g)))
                    .collect(),
                *index,
                max,
                cx,
            ),
            Self::Review { data, offset } => review_copy(p, data, *offset, max, cx),
        }
    }
}

fn counts(g: &LocalGroup) -> String {
    let mut parts = Vec::new();
    for (n, name) in [(g.tabs, "tab"), (g.folders, "folder"), (g.splits, "split")] {
        if n > 0 {
            parts.push(format!("{n} {name}{}", if n == 1 { "" } else { "s" }));
        }
    }
    if g.skipped > 0 {
        parts.push(format!("{} skipped", g.skipped));
    }
    parts.join(" · ")
}

fn item(p: Theme, row: &LocalItem) -> Div {
    let mut info = Vec::new();
    if !row.parent.is_empty() {
        info.push(format!("In {}", row.parent));
    }
    if !row.engine.is_empty() && row.engine != "Inherit" {
        info.push(row.engine.clone());
    }
    if row.split > 0 {
        info.push(format!("Split {}", row.split));
    }
    let body = vbox()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
            div()
                .w_full()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(row.title.clone()),
        )
        .when(!info.is_empty(), |b| {
            b.child(
                div()
                    .flex_none()
                    .w_full()
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child(info.join(" · ")),
            )
        })
        .when(!row.url.is_empty(), |b| {
            b.child(
                div()
                    .flex_none()
                    .w_full()
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child(row.url.clone()),
            )
        });
    hbox()
        .w_full()
        .flex_none()
        .items_start()
        .gap(px(10.))
        .py(px(8.))
        .pl(px(12. * row.depth.min(8) as f32))
        .border_b_1()
        .border_color(p.line)
        .child(
            icon(if row.folder { "folder" } else { "globe" }, 15.)
                .mt(px(1.))
                .text_color(p.quiet),
        )
        .child(body)
}

fn review_copy(p: Theme, review: &LocalReview, offset: usize, max: f32, cx: &mut Cx) -> Div {
    let g = &review.group;
    let count = review.items.len();
    let mut target = if g.essentials {
        "Add to synced Essentials".to_owned()
    } else if g.create_space {
        format!("New Space · {}", g.destination)
    } else {
        format!("Add to Space · {}", g.destination)
    };
    if g.engine != "Inherit" {
        target.push_str(&format!(" · {}", g.engine));
    }
    let notice = "Linked devices will receive the names and full addresses below. \
                  Check the links for private information. Sign-ins and history stay local.";
    let skipped = "Previously copied items are skipped. New items are also skipped when their \
                   folder was closed or moved to another Space.";
    let body = vbox()
        .id(("local-review", offset))
        .overflow_y_scroll()
        .max_h(px(max))
        .px(px(23.))
        .pb(px(10.))
        .gap(px(5.))
        .child(
            div()
                .flex_none()
                .w_full()
                .font_weight(FontWeight::MEDIUM)
                .child(target),
        )
        .child(note(p, "cloud", notice))
        .when(g.skipped > 0, |b| b.child(note(p, "info", skipped)))
        .children(
            review
                .items
                .iter()
                .skip(offset)
                .take(PAGE)
                .map(|row| item(p, row)),
        );
    popup_card(p)
        .w(px(566.))
        .child(heading(
            p,
            "layers",
            "Review local tabs",
            format!("{} · {}", g.name, counts(g)),
        ))
        .child(body)
        .child(
            hbox()
                .flex_none()
                .border_t_1()
                .border_color(p.line)
                .px(px(20.))
                .py(px(14.))
                .gap(px(8.))
                .when(count > PAGE, |bar| {
                    bar.child(step(p, "pageup", "chevron-up", offset > 0, cx))
                        .child(caption(
                            format!("{}–{} / {count}", offset + 1, (offset + PAGE).min(count)),
                            p.sub,
                        ))
                        .child(step(
                            p,
                            "pagedown",
                            "chevron-down",
                            offset + PAGE < count,
                            cx,
                        ))
                })
                .child(div().flex_1())
                .child(key(p, "back-copy", "Back", "backspace", false, cx))
                .child(key(p, "cancel-copy", "Cancel", "escape", false, cx))
                .child(key(p, "confirm-copy", "Copy to sync", "enter", true, cx)),
        )
}

impl Browser {
    pub(in crate::browser) fn copy_local(&mut self, cx: &mut Cx) {
        if self.transfer.is_some()
            || self.importing
            || self.sidebar.locked
            || self.preview.is_some()
            || !self.core.can_copy_local_tabs()
        {
            return;
        }
        let token = self.start_transfer("Reading local tabs…", cx);
        let session = self.core.clone();
        let cleanup = session.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { session.review_local_tabs() })
                .await;
            let ticket = result.as_ref().ok().map(|i| i.ticket.clone());
            let accepted = this
                .update(cx, |this, cx| {
                    if !this.accepts_transfer(&token) {
                        return false;
                    }
                    this.transfer = None;
                    match result {
                        Ok(groups) => this.transfer = Some(Transfer::Local(Copy::new(groups))),
                        Err(e) => this.tell(e.to_string()),
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !accepted && let Some(ticket) = ticket {
                cleanup.cancel_local_tabs(ticket);
            }
        })
        .detach();
    }

    pub(super) fn choose_local(&mut self, choice: usize, cx: &mut Cx) {
        let Some(Transfer::Local(Copy::Choices { groups, ticket, .. })) = &self.transfer else {
            return;
        };
        let Some((original, _)) = groups.get(choice) else {
            return;
        };
        match self.core.select_local_tabs(ticket.clone(), *original) {
            Ok(data) => {
                self.transfer = Some(Transfer::Local(Copy::Review {
                    data: Box::new(data),
                    offset: 0,
                }))
            }
            Err(e) => {
                self.dismiss_transfer();
                self.tell(e.to_string());
            }
        }
        cx.notify();
    }

    fn save_local_copy(&mut self, cx: &mut Cx) {
        let Some(Transfer::Local(Copy::Review { data, .. })) = self.transfer.take() else {
            return;
        };
        let session = self.core.clone();
        let token = self.start_transfer("Copying local tabs…", cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let ticket = data.ticket;
                    let saved = session.confirm_local_tabs(ticket.clone());
                    if saved.is_err() {
                        session.cancel_local_tabs(ticket);
                    }
                    saved
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.accepts_transfer(&token) {
                    return;
                }
                this.transfer = None;
                match result {
                    Ok(space) => {
                        if space.is_empty() {
                            this.update_side(cx);
                        } else {
                            this.switch_space(space, cx);
                        }
                        this.tell("Copied to sync. Select a tab to load it.");
                    }
                    Err(e) => this.tell(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn local_copy_key(&mut self, key: &str, cmd: bool, cx: &mut Cx) -> bool {
        let Some(Transfer::Local(copy)) = &mut self.transfer else {
            return false;
        };
        if key == "escape" {
            self.dismiss_transfer();
        } else {
            match copy {
                Copy::Choices { index, groups, .. } => {
                    let last = groups.len().saturating_sub(1);
                    match key {
                        "enter" | "space" | "choose" => {
                            let i = *index;
                            self.choose_local(i, cx);
                        }
                        "up" | "left" => *index = index.saturating_sub(1),
                        "down" | "right" => *index = (*index + 1).min(last),
                        "pageup" => *index = index.saturating_sub(PAGE),
                        "pagedown" => *index = (*index + PAGE).min(last),
                        "home" => *index = 0,
                        "end" => *index = last,
                        _ => {}
                    }
                }
                Copy::Review { data, offset } => match key {
                    "enter" if cmd => self.save_local_copy(cx),
                    "backspace" => {
                        self.dismiss_transfer();
                        self.copy_local(cx);
                    }
                    "left" | "up" | "pageup" => *offset = offset.saturating_sub(PAGE),
                    "right" | "down" | "pagedown" if *offset + PAGE < data.items.len() => {
                        *offset += PAGE
                    }
                    "home" => *offset = 0,
                    "end" => *offset = (data.items.len().saturating_sub(1) / PAGE) * PAGE,
                    _ => {}
                },
            }
        }
        cx.notify();
        true
    }
}
