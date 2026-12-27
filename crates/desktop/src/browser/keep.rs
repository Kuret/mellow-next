//! Keep the user’s choice bound to a session. Every child has its own home
//! Space with the same model ID. Never resolve a folder in a different stream.
use super::*;

pub(super) struct Offer {
    url: String,
    root: Arc<Session>,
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
                format!("Keep in {}", sidebar.space_name),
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
            Entry::new(
                "arrow-left",
                "Choose another Space",
                Op::Menu(Panel::Keep(self.url.clone())),
            )
            .gap(),
        );
        entries
    }

    pub(super) fn header(&self) -> (String, String) {
        let origin = mellow_session::site_origin(self.url.clone()).unwrap_or_default();
        let kind = if self.destination.is_isolated() {
            "an isolated"
        } else {
            "an ordinary"
        };
        (
            "Keep this address".into(),
            format!("Choose {kind} Space or a folder.\n{origin}"),
        )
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
                    root: main.clone(),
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
        entries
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
                                root,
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
        if self.preview_address() != Some(&offer.url)
            || !self
                .ordinary_core()
                .is_some_and(|s| Arc::ptr_eq(s, &offer.root))
            || self
                .kept_session(&offer.destination.isolated_id())
                .is_some_and(|known| !Arc::ptr_eq(known, &offer.destination))
        {
            self.tell("The page changed. Choose Keep again for its current address.");
            return;
        }
        match offer
            .destination
            .open_in_folder(offer.space.clone(), folder, offer.url.clone())
        {
            Ok(visit) => {
                self.end_preview(cx);
                self.enter_kept_partition(&offer.destination, cx);
                if self.sidebar.space_id != offer.space {
                    self.switch_space(offer.space.clone(), cx);
                }
                self.select(visit.id, cx);
            }
            Err(e) => self.tell(e.to_string()),
        }
    }
}
