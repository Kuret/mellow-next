//! Review an explicitly selected session file before changing the sidebar.
//! Only the regular browser model crosses the existing sync connection.
mod view;
use super::*;
use mellow_session::{LabError, ZenReport};
use std::{path::PathBuf, sync::Weak};

pub(super) enum Transfer {
    Busy(&'static str, Arc<()>),
    Review {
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
        matches!(&self.transfer, Some(Transfer::Busy(_, current)) if Weak::ptr_eq(&Arc::downgrade(current), token))
            && !self.sidebar.locked
            && (!self.core.is_protected() || self.core.protected_active())
    }

    pub(super) fn dismiss_transfer(&mut self) {
        if let Some(Transfer::Review { report, .. }) = self.transfer.take() {
            self.core.cancel_zen(report.ticket);
        }
    }

    pub(super) fn review_zen(&mut self, source: Option<PathBuf>, cx: &mut Cx) {
        if self.transfer.is_some()
            || self.importing
            || self.sidebar.locked
            || self.preview.is_some()
        {
            return;
        }
        let token = self.start_transfer("Reading Zen snapshot…", cx);
        let selection = source.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Review Zen snapshot".into()),
            })
        });
        let session = self.core.clone();
        let worker = cx.background_executor().clone();
        let cleanup = session.clone();
        let pending = token.clone();
        cx.spawn(async move |this, cx| {
            let result = async move {
                let file = match selection {
                    Some(picker) => picker
                        .await
                        .map_err(|_| LabError::ZenFormat)?
                        .map_err(|_| LabError::ZenFormat)?
                        .and_then(|mut items| items.pop()),
                    None => source,
                };
                let Some(path) = file else { return Ok(None) };
                if pending.upgrade().is_none() {
                    return Ok(None);
                }
                worker
                    .spawn(async move { session.review_zen_file(&path).map(Some) })
                    .await
            }
            .await;
            let ticket = result
                .as_ref()
                .ok()
                .and_then(|v| v.as_ref())
                .map(|r| r.ticket.clone());
            let accepted = this
                .update(cx, |this, cx| {
                    if !this.accepts_transfer(&token) {
                        return false;
                    }
                    this.transfer = None;
                    match result {
                        Ok(Some(report)) => {
                            this.transfer = Some(Transfer::Review {
                                report: Box::new(report),
                                current: HashSet::new(),
                                index: 0,
                            })
                        }
                        Err(e) => this.tell(e.to_string()),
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
        let token = self.start_transfer("Saving your sidebar…", cx);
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
            }) if !report.pins.is_empty() => {
                if next {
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
