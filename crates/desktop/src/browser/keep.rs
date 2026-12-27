//! Keep the user’s choice bound to a session. Every child has its own home
//! Space with the same model ID. Never resolve a folder in a different stream.
use super::*;

enum Source {
    Preview(Arc<Session>),
    // After unlock, the password window owns the final review. It has no
    // reference to the parent window, Preview session or previous tab.
    Unlocked(String),
}

pub(super) struct Offer {
    url: String,
    source: Source,
    destination: Arc<Session>,
    space: String,
}

impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer").finish_non_exhaustive()
    }
}

impl Offer {
    pub(super) fn choices(self: &Arc<Self>) -> Vec<Entry> {
        let sidebar = self.destination.workspace(self.space.clone());
        let mut entries = Vec::new();
        if !sidebar.locked && sidebar.space_id == self.space {
            entries.push(Entry::new(
                "plus",
                match &self.source {
                    Source::Preview(_) => format!("Keep in {}", sidebar.space_name),
                    Source::Unlocked(label) => format!("Keep in {label}"),
                },
                Op::Keep(self.clone(), String::new()),
            ));
            for folder in sidebar.rows.into_iter().filter(|row| row.folder) {
                let label = format!(
                    "{}{}",
                    " ".repeat(folder.depth.min(5) as usize),
                    folder.title
                );
                entries.push(Entry::new(
                    "folder",
                    label,
                    Op::Keep(self.clone(), folder.id),
                ));
            }
        }
        entries.push(
            match &self.source {
                Source::Preview(_) => Entry::new(
                    "arrow-left",
                    "Choose another Space",
                    Op::Menu(Panel::Keep(self.url.clone())),
                ),
                Source::Unlocked(_) => Entry::new("x", "Cancel", Op::Disabled),
            }
            .gap(),
        );
        entries
    }

    pub(super) fn header(&self) -> (String, String) {
        let note = if self.destination.is_protected() {
            "Only the address opens in this protected Space."
        } else if self.destination.is_isolated() {
            "Only the address opens in this isolated Space."
        } else {
            "Choose this Space or a folder."
        };
        ("Keep this address".into(), note.into())
    }

    pub(super) fn address_row(&self, theme: Theme) -> Div {
        // Separate the origin from the path so even a long query cannot
        // obscure which site would open. A wrapped suffix can scroll.
        let origin = mellow_session::site_origin(self.url.clone()).unwrap_or_default();
        let rest = self.url.strip_prefix(&origin).unwrap_or(&self.url);
        let mut row = vbox()
            .flex_none()
            .mx(px(6.))
            .mb(px(8.))
            .p(px(9.))
            .rounded(px(9.))
            .bg(theme.field)
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(theme.ink);
        if !origin.is_empty() {
            row = row.child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .w_full()
                    .child(origin.clone()),
            );
        }
        if !rest.is_empty() && rest != "/" {
            row = row.child(
                vbox()
                    .id("incoming-address")
                    .overflow_y_scroll()
                    .max_h(px(68.))
                    .text_color(theme.sub)
                    .child(div().flex_none().w_full().child(rest.to_owned())),
            );
        }
        row
    }
}

impl Browser {
    pub(super) fn keep_spaces(&self, url: &str) -> Vec<Entry> {
        let Some(main) = self.ordinary_core() else {
            return vec![];
        };
        let mut spaces = main.sidebar().spaces;
        let active = self.core.isolated_id();
        spaces.sort_by_key(|s| s.id != self.sidebar.space_id);
        let mut entries: Vec<_> = spaces
            .into_iter()
            .map(|space| {
                let offer = Offer {
                    url: url.into(),
                    source: Source::Preview(main.clone()),
                    destination: main.clone(),
                    space: space.id,
                };
                Entry::new(
                    "layers",
                    space.name,
                    Op::Menu(Panel::Destination(Arc::new(offer))),
                )
                .hint("›")
            })
            .collect();
        for entry in main.isolated_spaces() {
            let current = active.as_ref() == Some(&entry.id);
            let item = Entry::new("box", entry.label, Op::KeepIsolated(url.into(), entry.id))
                .hint("Isolated  ›");
            if current {
                entries.insert(0, item);
            } else {
                entries.push(item);
            }
        }
        entries.extend(main.protected_spaces().into_iter().map(|entry| {
            Entry::new(
                "lock",
                entry.label.clone(),
                Op::KeepProtected(url.into(), entry),
            )
            .hint("Unlock  ›")
        }));
        entries
    }

    // Only the protected window may read the destination's folder list.
    pub(super) fn review_protected_link(&mut self, label: String, url: String) {
        if self.core.is_protected() && self.core.protected_active() {
            let offer = Offer {
                url,
                destination: self.core.clone(),
                source: Source::Unlocked(label),
                space: self.sidebar.space_id.clone(),
            };
            self.popup(
                Panel::Destination(Arc::new(offer)),
                point(px(16.), px(104.)),
            );
        }
    }

    pub(super) fn choose_isolated(&mut self, url: String, id: String, at: Pos, cx: &mut Cx) {
        if self.preview_address() != Some(&url) {
            self.tell("The page changed. Choose Keep again for its current address.");
            return;
        }
        let Some(main) = self.ordinary_core().cloned() else {
            return;
        };
        let root = main.clone();
        let existing = self.kept_session(&Some(id.clone())).cloned();
        self.importing = true;
        cx.spawn(async move |entity, cx| {
            // Opening the local store can take time. Neither the address nor
            // any other part of Preview goes through this lookup.
            let result = match existing {
                Some(child) => Ok(child),
                None => {
                    cx.background_executor()
                        .spawn(async move { main.open_isolated(id) })
                        .await
                }
            };
            let _ = entity.update(cx, |this, cx| {
                this.importing = false;
                cx.notify();
                if this.sidebar.locked
                    || !this.ordinary_core().is_some_and(|s| Arc::ptr_eq(s, &root))
                {
                    return;
                }
                if this.preview_address() != Some(&url) {
                    this.tell("The page changed. Choose Keep again for its current address.");
                    return;
                }
                match result {
                    Ok(destination) => {
                        let space = destination.sidebar().space_id;
                        this.popup(
                            Panel::Destination(Arc::new(Offer {
                                url,
                                source: Source::Preview(root),
                                destination,
                                space,
                            })),
                            at,
                        );
                    }
                    Err(error) => this.tell(error.to_string()),
                }
            });
        })
        .detach();
    }

    pub(super) fn keep_preview(&mut self, offer: Arc<Offer>, folder: String, cx: &mut Cx) {
        // A redirect, POST or remote move can arrive with the menu open.
        let valid = match &offer.source {
            Source::Unlocked(_) => {
                self.preview.is_none()
                    && Arc::ptr_eq(&offer.destination, &self.core)
                    && self.core.is_protected()
                    && self.core.protected_active()
            }
            Source::Preview(root) => {
                self.preview_address() == Some(&offer.url)
                    && self.ordinary_core().is_some_and(|s| Arc::ptr_eq(s, root))
                    && self
                        .kept_session(&offer.destination.isolated_id())
                        .is_none_or(|known| Arc::ptr_eq(known, &offer.destination))
            }
        };
        if !valid {
            self.tell("The page changed. Choose Keep again for its current address.");
            return;
        }
        match offer
            .destination
            .open_in_folder(offer.space.clone(), folder, offer.url.clone())
        {
            Ok(visit) => {
                if matches!(offer.source, Source::Unlocked(_)) {
                    // This window never hosted Preview. Refresh its sidebar
                    // before selecting the new tab by ID.
                    self.update_side(cx);
                } else {
                    self.end_preview(cx);
                    self.enter_kept_partition(&offer.destination, cx);
                }
                if self.sidebar.space_id != offer.space {
                    self.switch_space(offer.space.clone(), cx);
                }
                self.select(visit.id, cx);
            }
            Err(e) => self.tell(e.to_string()),
        }
    }
}
