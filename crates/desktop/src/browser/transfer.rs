//! Review a chosen session file or the local sidebar before copying anything.
//! Only reviewed edits enter the chosen Space’s encrypted stream.
mod local;
mod view;
use super::*;
use mellow_session::{LabError, ZenReport};
use std::{path::PathBuf, sync::Weak};

pub(super) enum Transfer {
    Busy(&'static str, Arc<()>),
    Local(local::Copy),
    Destinations {
        files: Vec<PathBuf>,
        entries: Vec<mellow_session::ProtectedEntry>,
        index: usize,
    },
    Review {
        files: Vec<PathBuf>,
        adding: Option<Arc<()>>,
        report: Box<ZenReport>,
        current: HashSet<String>,
        index: usize,
    },
    Backup {
        saved: Box<Sidebar>,
        offset: usize,
        deleting: bool,
    },
}

const PAGE: usize = 6;

// Essentials keep their own per-tile choice even on a large import.
fn ordinary_pin_action(report: &ZenReport, current: &HashSet<String>) -> Option<(usize, bool)> {
    let mut pins = report.pins.iter().filter(|pin| !pin.essential);
    let count = pins.clone().count();
    (count > 1).then(|| (count, !pins.all(|pin| current.contains(&pin.tab))))
}

// Adding a file reads the first file again. Carry only the exact address
// pairs the user chose, even if a changed snapshot reuses the same tab ID.
fn retained_pins(previous: &Option<Transfer>, next: &ZenReport) -> HashSet<String> {
    let Some(Transfer::Review {
        current, report, ..
    }) = previous
    else {
        return HashSet::new();
    };
    let chosen: HashSet<_> = report
        .pins
        .iter()
        .filter(|pin| current.contains(&pin.tab))
        .collect();
    next.pins
        .iter()
        .filter(|pin| chosen.contains(*pin))
        .map(|pin| pin.tab.clone())
        .collect()
}

impl Browser {
    fn start_transfer(&mut self, message: &'static str, cx: &mut Cx) -> Weak<()> {
        self.dismiss();
        self.message = None;
        self.edge = None;
        self.outlet = None;
        let token = Arc::new(());
        self.transfer = Some(Transfer::Busy(message, token.clone()));
        cx.notify();
        Arc::downgrade(&token)
    }

    fn accepts_transfer(&self, token: &Weak<()>) -> bool {
        let current = match &self.transfer {
            Some(
                Transfer::Busy(_, current)
                | Transfer::Review {
                    adding: Some(current),
                    ..
                },
            ) => current,
            _ => return false,
        };
        Weak::ptr_eq(&Arc::downgrade(current), token)
            && !self.sidebar.locked
            && (!self.core.is_protected() || self.core.protected_active())
    }

    pub(super) fn dismiss_transfer(&mut self) {
        match self.transfer.take() {
            Some(Transfer::Review { report, .. }) => self.core.cancel_zen(report.ticket),
            Some(Transfer::Local(copy)) => self.core.cancel_local_tabs(copy.ticket()),
            _ => {}
        }
    }

    pub(super) fn review_zen(&mut self, source: Option<Vec<PathBuf>>, cx: &mut Cx) {
        if self.transfer.is_some()
            || self.importing
            || self.sidebar.locked
            || self.preview.is_some()
        {
            return;
        }
        let token = self.start_transfer("Reading Zen snapshot…", cx);
        self.read_zen(source, token, None, cx);
    }

    fn add_open_tabs(&mut self, cx: &mut Cx) {
        let Some(Transfer::Review {
            files,
            adding,
            report,
            ..
        }) = &mut self.transfer
        else {
            return;
        };
        let [first] = files.as_slice() else { return };
        if adding.is_some() || self.sidebar.locked || self.core.is_protected() {
            return;
        }
        let ticket =
            (report.can_import || !report.sources.is_empty()).then(|| report.ticket.clone());
        let prior = (first.clone(), ticket);
        let token = Arc::downgrade(adding.insert(Arc::new(())));
        self.message = None;
        self.read_zen(None, token, Some(prior), cx);
        cx.notify();
    }

    fn read_zen(
        &mut self,
        source: Option<Vec<PathBuf>>,
        token: Weak<()>,
        prior: Option<(PathBuf, Option<String>)>,
        cx: &mut Cx,
    ) {
        // Keep the original review (including its pin choices) until the
        // new review is ready. A file dialog can be cancelled at any time.
        let selection = source.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: prior.is_none(),
                prompt: Some(
                    if prior.is_some() {
                        "Add open tabs"
                    } else {
                        "Review Zen files"
                    }
                    .into(),
                ),
            })
        });
        let session = self.core.clone();
        let worker = cx.background_executor().clone();
        let cleanup = session.clone();
        let pending = token.clone();
        cx.spawn(async move |this, cx| {
            let result = async move {
                let files = match selection {
                    Some(picker) => picker
                        .await
                        .map_err(|_| LabError::ZenFormat)?
                        .map_err(|_| LabError::ZenFormat)?,
                    None => source,
                };
                let Some(mut paths) = files.filter(|files| !files.is_empty()) else {
                    return Ok(None);
                };
                if pending.upgrade().is_none() {
                    return Ok(None);
                }
                worker
                    .spawn(async move {
                        let replacing = prior.and_then(|(first, ticket)| {
                            paths.insert(0, first);
                            ticket
                        });
                        let files = paths.iter().map(PathBuf::as_path).collect::<Vec<_>>();
                        session
                            .review_zen_paths(&files, replacing.as_deref())
                            .map(|report| Some((report, paths)))
                    })
                    .await
            }
            .await;
            let ticket = result
                .as_ref()
                .ok()
                .and_then(|v| v.as_ref())
                .map(|(r, _)| r.ticket.clone());
            let accepted = this
                .update(cx, |this, cx| {
                    if !this.accepts_transfer(&token) {
                        return false;
                    }
                    if let Some(Transfer::Review { adding, .. }) = &mut this.transfer {
                        *adding = None;
                    } else {
                        this.transfer = None;
                    }
                    match result {
                        Ok(Some((report, paths))) => {
                            this.transfer = Some(Transfer::Review {
                                files: if this.core.is_protected() {
                                    vec![]
                                } else {
                                    paths
                                },
                                adding: None,
                                current: retained_pins(&this.transfer, &report),
                                report: Box::new(report),
                                index: 0,
                            })
                        }
                        Err(e) => {
                            if matches!(e, LabError::ZenChanged | LabError::Locked) {
                                this.dismiss_transfer();
                            }
                            this.tell(e.to_string());
                        }
                        _ => {}
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !accepted && let Some(ticket) = ticket {
                cleanup.cancel_zen(ticket);
            }
        })
        .detach();
    }

    // A native picker would deactivate and close a protected window. Pick
    // files first. The unlocked child reads them again and issues its own
    // review ticket. Only that ticket can authorize changes in that Space.
    fn protected_import(&mut self, cx: &mut Cx) {
        let Some(Transfer::Review { report, files, .. }) = &self.transfer else {
            return;
        };
        if files.is_empty()
            || self.core.is_isolated()
            || (report.protected_tabs == 0 && report.protected_spaces == 0)
        {
            return;
        }
        let files = files.clone();
        let entries = self.core.protected_spaces();
        self.dismiss_transfer();
        self.transfer = Some(Transfer::Destinations {
            files,
            entries,
            index: 0,
        });
        cx.notify();
    }

    fn choose_import(&mut self, which: usize, cx: &mut Cx) {
        match &self.transfer {
            Some(Transfer::Destinations { files, entries, .. }) if which <= entries.len() => {
                let entry = entries.get(which).cloned();
                let paths = files.clone();
                self.transfer = None;
                self.prompt_zen(entry, paths, cx);
            }
            Some(Transfer::Review { report, files, .. }) if which < report.sources.len() => {
                match self
                    .core
                    .select_zen_source(report.ticket.clone(), which as u32)
                {
                    Ok(report) => {
                        self.transfer = Some(Transfer::Review {
                            adding: None,
                            report: Box::new(report),
                            files: files.clone(),
                            current: HashSet::new(),
                            index: 0,
                        })
                    }
                    Err(error) => {
                        self.dismiss_transfer();
                        self.tell(error.to_string());
                    }
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn zen_picker_key(&mut self, key: &str, cx: &mut Cx) -> bool {
        let (index, count) = match &mut self.transfer {
            Some(Transfer::Destinations { index, entries, .. }) => (index, entries.len() + 1),
            Some(Transfer::Review { index, report, .. }) if !report.sources.is_empty() => {
                (index, report.sources.len())
            }
            _ => return false,
        };
        match key {
            "enter" | "space" => {
                let choice = *index;
                self.choose_import(choice, cx);
            }
            "escape" => self.dismiss_transfer(),
            "up" | "left" => *index = index.saturating_sub(1),
            "down" | "right" => *index = (*index + 1).min(count - 1),
            "pageup" => *index = index.saturating_sub(PAGE),
            "pagedown" => *index = (*index + PAGE).min(count - 1),
            "home" => *index = 0,
            "end" => *index = count - 1,
            _ => {}
        }
        cx.notify();
        true
    }

    fn import_zen(&mut self, cx: &mut Cx) {
        if !matches!(&self.transfer, Some(Transfer::Review{report,..}) if report.can_import) {
            return;
        }
        let Some(Transfer::Review {
            report, current, ..
        }) = self.transfer.take()
        else {
            return;
        };
        let session = self.core.clone();
        let token = self.start_transfer("Saving the import…", cx);
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        session.confirm_zen(report.ticket, current.into_iter().collect())
                    })
                    .await;
            let _ = this.update(cx, |this, cx| {
                if !this.accepts_transfer(&token) {
                    return;
                }
                this.transfer = None;
                match result {
                    Ok(space) => {
                        this.switch_space(space, cx);
                        this.tell("Import complete. Select a tab to load it.");
                    }
                    Err(e) => this.tell(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn recovery_copy(&mut self, space: String, cx: &mut Cx) {
        let token = self.start_transfer("Reading the recovery copy…", cx);
        let session = self.core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { session.before_import(space) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.accepts_transfer(&token) {
                    return;
                }
                this.transfer = None;
                match result {
                    Ok(Some(saved)) => {
                        this.transfer = Some(Transfer::Backup {
                            saved: Box::new(saved),
                            offset: 0,
                            deleting: false,
                        })
                    }
                    Ok(None) => this.tell("There’s no recovery copy on this device yet."),
                    Err(e) => this.tell(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_copy(&mut self, cx: &mut Cx) {
        if let Some(Transfer::Backup { deleting, .. }) = self.transfer.as_mut() {
            if !*deleting {
                *deleting = true;
            } else if let Err(e) = self.core.forget_before_import() {
                self.tell(e.to_string());
            } else {
                self.transfer = None;
                self.tell("Recovery copy deleted.");
            }
        }
        cx.notify();
    }

    fn copy_tab(&mut self, id: &str, cx: &mut Cx) {
        let Some(Transfer::Backup {
            saved,
            deleting: false,
            ..
        }) = &self.transfer
        else {
            return;
        };
        let Some(row) = saved
            .essentials
            .iter()
            .chain(&saved.rows)
            .find(|r| r.id == id && !r.folder)
        else {
            return;
        };
        let url = row.url.clone();
        self.transfer = None;
        self.open(url, false, cx);
        cx.notify();
    }

    fn choose_pin(&mut self, pin: usize, use_current: bool, cx: &mut Cx) {
        if let Some(Transfer::Review {
            report,
            current,
            index,
            ..
        }) = &mut self.transfer
            && let Some(p) = report.pins.get(pin)
            && *index == pin
        {
            if use_current {
                current.insert(p.tab.clone());
            } else {
                current.remove(&p.tab);
            }
            cx.notify();
        }
    }

    pub(super) fn transfer_key(&mut self, key: &str, cmd: bool, cx: &mut Cx) {
        if matches!(
            &self.transfer,
            Some(Transfer::Review {
                adding: Some(_),
                ..
            })
        ) {
            if key == "escape" {
                self.dismiss_transfer();
                cx.notify();
            }
            return;
        }
        if cmd && key == "o" && matches!(self.transfer, Some(Transfer::Review { .. })) {
            self.add_open_tabs(cx);
            return;
        }
        if self.local_copy_key(key, cmd, cx) || self.zen_picker_key(key, cx) {
            return;
        }
        if cmd && key == "p" {
            self.protected_import(cx);
            return;
        }
        let next = matches!(key, "right" | "down" | "pagedown");
        let previous = matches!(key, "left" | "up" | "pageup");
        match &mut self.transfer {
            Some(Transfer::Backup { deleting: true, .. }) if key == "escape" => {
                if let Some(Transfer::Backup { deleting, .. }) = &mut self.transfer {
                    *deleting = false;
                }
            }
            Some(Transfer::Review { .. } | Transfer::Backup { .. }) if key == "escape" => {
                self.dismiss_transfer();
            }
            Some(Transfer::Review { .. }) if cmd && key == "enter" => {
                self.import_zen(cx);
            }
            Some(Transfer::Review {
                report,
                current,
                index,
                ..
            }) if !report.pins.is_empty() => {
                if cmd && key == "a" {
                    if let Some((_, use_current)) = ordinary_pin_action(report, current) {
                        for pin in report.pins.iter().filter(|pin| !pin.essential) {
                            if use_current {
                                current.insert(pin.tab.clone());
                            } else {
                                current.remove(&pin.tab);
                            }
                        }
                    }
                } else if next {
                    *index = (*index + 1).min(report.pins.len() - 1);
                } else if previous {
                    *index = index.saturating_sub(1);
                } else if key == "space" {
                    let tab = &report.pins[*index].tab;
                    if !current.remove(tab) {
                        current.insert(tab.clone());
                    }
                }
            }
            Some(Transfer::Backup {
                saved,
                offset,
                deleting: false,
            }) => {
                let count = saved.rows.len() + saved.essentials.len();
                if matches!(key, "left" | "right") {
                    let i = saved
                        .spaces
                        .iter()
                        .position(|sp| sp.id == saved.space_id)
                        .unwrap_or(0);
                    let n = saved.spaces.len();
                    let space = saved.spaces[if next { (i + 1) % n } else { (i + n - 1) % n }]
                        .id
                        .clone();
                    self.recovery_copy(space, cx);
                } else if next && *offset + PAGE < count {
                    *offset += PAGE;
                } else if previous {
                    *offset = offset.saturating_sub(PAGE);
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{HashSet, Transfer, ZenReport, retained_pins};
    use mellow_session::ZenPin;

    #[test]
    fn adding_a_session_file_only_keeps_unchanged_address_choices() {
        let pin = |name: &str| ZenPin {
            tab: name.to_string(),
            pinned_url: "https://lake.test/".to_string(),
            current_url: "https://lake.test/news".to_string(),
            essential: false,
        };
        let report = ZenReport {
            pins: [
                "same",
                "rewritten",
                "new-home",
                "kind",
                "removed",
                "unchecked",
            ]
            .map(pin)
            .into(),
            ..Default::default()
        };
        let mut next = report.clone();
        next.pins[1].current_url.push_str("/more");
        next.pins[2].pinned_url.push_str("shop");
        next.pins[3].essential = true;
        next.pins.remove(4);
        next.pins.reverse();
        let previous = Transfer::Review {
            current: report.pins.iter().take(5).map(|p| p.tab.clone()).collect(),
            files: vec![],
            adding: None,
            report: Box::new(report),
            index: 0,
        };
        assert_eq!(
            retained_pins(&Some(previous), &next),
            HashSet::from(["same".into()])
        );
    }
}
