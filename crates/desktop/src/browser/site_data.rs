//! Site data is local to one encrypted browser profile and one device.
//! Changing storage never sends close commands or replays page requests.
use super::*;
use mellow_model::Id;
use std::sync::Weak;

fn clear_retired(core: &Session) -> Result<(), mellow_session::LabError> {
    #[cfg(target_os = "macos")]
    return core.clear_retired_sites_with_apple_webkit(mellow_desktop::page::remove_named);
    #[cfg(not(target_os = "macos"))]
    core.clear_retired_sites()
}

#[derive(Clone, Debug)]
pub(super) struct Change {
    owner: Weak<Session>,
    previous: Option<Id>,
    keep: bool,
}

impl Change {
    fn enabling(&self) -> bool {
        self.keep && self.previous.is_none()
    }
    fn disabling(&self) -> bool {
        !self.keep && self.previous.is_some()
    }

    pub(super) fn confirmation(&self) -> Vec<Entry> {
        let confirm = if self.enabling() {
            Entry::new(
                "hard-drive",
                "Save site data",
                Op::ChangeSites(self.clone()),
            )
        } else {
            let label = if self.disabling() {
                "Turn off and clear"
            } else {
                "Clear site data"
            };
            Entry::new("trash-2", label, Op::ChangeSites(self.clone())).danger()
        };
        vec![
            Entry::new("arrow-left", "Cancel", Op::Menu(Panel::Sites)),
            confirm,
        ]
    }

    pub(super) fn header(&self, core: &Session) -> (String, String) {
        let scope = if core.is_isolated() {
            "this isolated Space"
        } else {
            "all ordinary Spaces"
        };
        let (title, details) = if self.enabling() {
            (
                "Keep site data after quitting?",
                if core.is_protected() {
                    "You’ll start with a fresh session. The Space password does not protect cookies or other site data on disk. Saved engine files rely on your operating system for protection."
                } else {
                    "You’ll start with a fresh session. Saved engine files rely on your operating system for protection."
                },
            )
        } else if self.disabling() {
            (
                "Stop saving site data?",
                "Saved site data will be deleted from this device. Future sessions will be temporary.",
            )
        } else {
            (
                "Clear site data?",
                "History and downloaded files won’t be deleted.",
            )
        };
        (
            title.into(),
            format!(
                "{details}\n\nThis signs you out of sites in {scope} and stops downloads. Tabs stay in the sidebar. Unsaved edits and recovery copies will be lost."
            ),
        )
    }
}

fn interval_name(days: u16) -> &'static str {
    match days {
        1 => "1 day",
        7 => "7 days",
        30 => "30 days",
        _ => "Off",
    }
}

impl Browser {
    pub(super) fn site_options(&self) -> Vec<Entry> {
        let previous = self.storage.generation();
        let change = |keep| {
            Op::Menu(Panel::ConfirmSites(Change {
                owner: Arc::downgrade(&self.core),
                previous,
                keep,
            }))
        };
        let saved = previous.is_some();
        let mut options = vec![
            Entry::new(
                if saved { "check" } else { "hard-drive" },
                "Keep site data after quitting",
                change(!saved),
            )
            .hint(if saved { "On" } else { "Off" }),
            Entry::new("trash-2", "Clear site data…", change(saved)).danger(),
        ];
        if saved {
            options.push(
                Entry::new(
                    "clock-3",
                    "Clear automatically",
                    Op::Menu(Panel::SiteInterval),
                )
                .hint(interval_name(self.site_days)),
            );
        }
        options.push(Entry::new("arrow-left", "Settings", Op::Menu(Panel::Settings)).gap());
        options
    }

    pub(super) fn interval_header(&self) -> (String, String) {
        let when = if self.core.is_isolated() {
            "The next time you open this isolated Space after the interval, Mellow Next will sign you out of its sites in every engine."
        } else {
            "The next time you open this profile after the interval, Mellow Next will sign you out of sites in every ordinary Space on this device."
        };
        (
            "Clear site data automatically".into(),
            format!("{when} Tabs and history stay. Open pages won’t be interrupted."),
        )
    }

    pub(super) fn site_intervals(&self) -> Vec<Entry> {
        let mut options = vec![Entry::new(
            "arrow-left",
            "Site data",
            Op::Menu(Panel::Sites),
        )];
        if let Some(id) = self.storage.generation() {
            for days in [0, 1, 7, 30] {
                options.push(Entry::new(
                    if self.site_days == days {
                        "check"
                    } else {
                        "clock-3"
                    },
                    interval_name(days),
                    Op::SetSiteInterval(id, days),
                ));
            }
        }
        options
    }

    pub(super) fn set_site_interval(&mut self, id: Id, days: u16, at: Pos, cx: &mut Cx) {
        if self.importing
            || self.sidebar.locked
            || self.preview.is_some()
            || self.storage.generation() != Some(id)
        {
            return;
        }
        self.popup(Panel::Sites, at);
        if days == self.site_days {
            return;
        }
        let core = self.core.clone();
        let worker = cx.background_executor().clone();
        self.importing = true;
        cx.spawn(async move |entity, cx| {
            let owner = core.clone();
            let result = worker
                .spawn(async move { owner.set_site_interval(id, days) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.importing = false;
                if Arc::ptr_eq(&core, &this.core)
                    && this.storage.generation() == Some(id)
                    && !this.sidebar.locked
                {
                    if result.is_ok() {
                        this.site_days = days;
                    } else {
                        this.tell("Couldn’t save automatic site data clearing. Try again.");
                    }
                } else if result.is_ok()
                    && let Some(parked) = this
                        .parked
                        .values_mut()
                        .find(|p| p.storage.generation() == Some(id))
                {
                    parked.site_days = days;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn temporary_restart(&self) -> bool {
        self.storage.generation().is_some()
            && self.page().is_some_and(Page::uses_temporary_site_data)
    }

    pub(super) fn site_header(&self) -> (String, String) {
        if self.temporary_restart() {
            return (
                "Temporary session".into(),
                "This tab restarted while other tabs were still using the saved site data. Its cookies and sign-ins are temporary. These settings still apply to the saved site data.".into(),
            );
        }
        let scope = if self.core.is_isolated() {
            "Only this isolated Space uses this site data."
        } else {
            "Ordinary Spaces share this site data."
        };
        let rule = if self.storage.generation().is_some() {
            "Saved files rely on your operating system for protection."
        } else if self.core.is_protected() {
            "Locking this Space or quitting clears this data."
        } else if self.core.is_isolated() {
            "It’s on disk while this Space is open. Locking this Space or quitting deletes it. After a crash, it can stay on disk until you open Mellow Next again."
        } else {
            "It’s on disk while Mellow Next is open. Quitting deletes it. After a crash, it can stay on disk until you open Mellow Next again."
        };
        let ladybird = if self.tab_engines().supports("Ladybird") {
            " Ladybird keeps IndexedDB for the current session only."
        } else {
            ""
        };
        (
            "Site data".into(),
            format!(
                "{scope} Each engine keeps its own sign-ins, cookies and storage on this device. {rule}{ladybird}"
            ),
        )
    }

    pub(super) fn prepare_storage(&mut self, retry: Option<&mut Cx>) -> bool {
        // Automatic clearing must not take the old rules along either.
        if self.blocker.migration.is_some() {
            return false;
        }
        if self.storage.in_use() {
            return true;
        }
        let Ok(state) = self.core.site_storage() else {
            // Expired stores must never reopen on a cleanup failure. Let
            // the next user action retry after freeing any retired slots.
            if let Some(cx) = retry {
                let owner = self.core.clone();
                cx.background_executor()
                    .spawn(async move {
                        let _ = clear_retired(&owner);
                    })
                    .detach();
            }
            self.tell("Couldn’t open site data on this device.");
            return false;
        };
        self.site_days = state.clear_after_days;
        if state.cleared {
            self.tell("Site data cleared as scheduled. Tabs and history stay.");
        }
        if self.core.is_protected() {
            self.storage = mellow_desktop::page::Storage::restricted(state.saved);
        } else if self.core.is_isolated() {
            if let Some(store) = state.saved {
                self.storage = mellow_desktop::page::Storage::saved(store);
            }
        } else {
            // Ordinary Spaces share sign-ins, never their blocking rules.
            self.storage = mellow_desktop::page::Storage::keyed(state.saved);
            self.filtered.clear();
        }
        if state.needs_cleanup
            && let Some(cx) = retry
        {
            let core = self.core.clone();
            cx.spawn(async move |entity, cx| {
                let owner = core.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { clear_retired(&core) })
                    .await;
                if result.is_err() {
                    let _ = entity.update(cx, |this, cx| {
                        if Arc::ptr_eq(&owner, &this.core) && !this.sidebar.locked {
                            this.tell(
                                "Some old site data is still on disk. Quit and reopen to retry.",
                            );
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        true
    }

    fn stop_site_pages(&mut self, cx: &mut Cx) -> mellow_host::SiteData {
        self.mouse_page = None;
        self.resize = None;
        // Its panes are open pages of this same profile.
        self.end_comparison(cx);
        for (id, mut page) in self.pages.drain() {
            if page.document.detached()
                && let Some((_, icon)) = self.icons.remove(&id)
            {
                cx.drop_image(icon, None);
            }
            page.retire(cx);
        }
        if self.row(&self.active).is_none() {
            self.active.clear();
            self.layout = None;
            self.saved();
        }
        self.history.retain(|_, id| !id.starts_with("local-"));
        self.tab_list.invalidate();
        self.storage.retire()
    }

    pub(super) fn change_sites(&mut self, change: Change, cx: &mut Cx) {
        if self.preview.is_some()
            || self.importing
            || self.sidebar.locked
            || !change.owner.ptr_eq(&Arc::downgrade(&self.core))
            || change.previous != self.storage.generation()
        {
            return;
        }
        self.dismiss();
        self.importing = true;
        let core = self.core.clone();
        cx.spawn(async move |entity, cx| {
            let owner = core.clone();
            // Commit the new policy before touching a single live tab.
            let result = cx
                .background_executor()
                .spawn(async move { owner.change_site_storage(change.previous, change.keep) })
                .await;
            let Ok(Some(retired)) = entity.update(cx, |this, cx| {
                if !Arc::ptr_eq(&core, &this.core) || this.sidebar.locked {
                    return None;
                }
                if result.is_err() {
                    this.importing = false;
                    this.tell("Couldn’t change site data. Your pages are still open.");
                    cx.notify();
                    return None;
                }
                let storage = this.stop_site_pages(cx);
                this.tell("Closing pages…");
                cx.notify();
                Some(storage)
            }) else {
                return;
            };
            let owner = core.clone();
            let clean = cx
                .background_executor()
                .spawn(async move {
                    drop(retired);
                    clear_retired(&owner)
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.importing = false;
                if !Arc::ptr_eq(&core, &this.core) || this.sidebar.locked {
                    return;
                }
                if this.prepare_storage(None) {
                    this.tell(if clean.is_err() {
                        "Some old site data is still on disk. Quit and reopen to retry."
                    } else if change.enabling() {
                        "Site data will stay on this device after you quit."
                    } else if change.disabling() {
                        "Site data cleared. Future sessions are temporary."
                    } else {
                        "Site data cleared."
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}
