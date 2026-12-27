//! A file input can request a picker, never supply a local path. Selecting
//! opens handles for review. Only the separate Share button releases copies.
mod card;
use super::*;
use mellow_host::FileSelection;

enum Stage {
    Requested,
    Choosing,
    Review(FileSelection),
    Preparing(usize),
}

pub(super) struct Picker {
    tab: String,
    ticket: u64,
    stage: Stage,
    primary: bool,
    opened: Instant,
}

impl Picker {
    fn can_share(&self) -> bool {
        matches!(self.stage, Stage::Requested | Stage::Review(_))
            && self.opened.elapsed() >= Duration::from_millis(250)
    }
}

impl Browser {
    fn picking(&self, ticket: u64) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|p| p.ticket == ticket && p.tab == self.active)
            && self
                .page()
                .and_then(Page::pending_upload)
                .is_some_and(|(active, _)| active == ticket)
    }

    pub(super) fn sync_picker(&mut self) -> bool {
        let eligible = self.editing.is_none()
            && self.switcher.is_none()
            && self.menu.is_none()
            && !self.sidebar.locked
            && self.preview.is_none()
            && !self.importing
            && self.transfer.is_none()
            && self.gate.is_none()
            && self.resize.is_none()
            && self.question.is_none()
            && !self.core.is_protected();
        let mut changed = false;
        if let Some(picker) = &self.picker {
            if eligible && self.picking(picker.ticket) {
                return false;
            }
            self.cancel_picker();
            changed = true;
        }
        let Some((ticket, _)) = self.page().and_then(Page::pending_upload) else {
            return changed;
        };
        if !eligible {
            self.page_mut().unwrap().answer_upload(ticket, None);
            return changed;
        }
        self.edge = None;
        self.peek = false;
        self.picker = Some(Picker {
            tab: self.active.clone(),
            ticket,
            stage: Stage::Requested,
            primary: false,
            opened: Instant::now(),
        });
        true
    }

    pub(super) fn cancel_picker(&mut self) {
        if let Some(picker) = self.picker.take()
            && let Some(page) = self.pages.get_mut(&picker.tab)
        {
            page.answer_upload(picker.ticket, None);
        }
    }

    pub(super) fn picker_key(&mut self, e: &KeyDownEvent, w: &Window, cx: &mut Cx) {
        let Some(p) = &mut self.picker else {
            return;
        };
        let ticket = p.ticket;
        match e.keystroke.key.as_str() {
            "escape" => self.cancel_picker(),
            "tab" if matches!(p.stage, Stage::Requested | Stage::Review(_)) => {
                p.primary = !p.primary
            }
            "enter" | "space" if !e.is_held => {
                if p.primary {
                    self.picker_primary(ticket, w, cx);
                } else {
                    self.cancel_picker();
                }
            }
            _ => {}
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn picker_primary(&mut self, ticket: u64, w: &Window, cx: &mut Cx) {
        if !w.is_window_active() || !self.picking(ticket) {
            return;
        }
        let Some(picker) = &mut self.picker else {
            return;
        };
        if !picker.can_share() {
            return;
        }
        picker.primary = false;
        match std::mem::replace(&mut picker.stage, Stage::Choosing) {
            Stage::Requested => self.choose_files(ticket, cx),
            Stage::Review(files) => {
                picker.stage = Stage::Preparing(files.entries().len());
                self.prepare_files(ticket, files, cx);
            }
            Stage::Preparing(_) | Stage::Choosing => unreachable!(),
        }
        cx.notify();
    }

    fn choose_files(&mut self, ticket: u64, cx: &mut Cx) {
        let Some(page) = self.page() else { return };
        let Some(target) = page.upload_target(ticket) else {
            self.cancel_picker();
            return;
        };
        let multiple = page
            .pending_upload()
            .is_some_and(|(_, request)| request.multiple);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple,
            prompt: Some("Review".into()),
        });
        let worker = cx.background_executor().clone();
        cx.spawn(async move |entity, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => worker
                    .spawn(async move { target.choose(paths).map(Some).map_err(|e| e.to_string()) })
                    .await,
                Ok(Ok(_)) => Ok(None),
                _ => Err("Couldn’t open the file picker.".into()),
            };
            let _ = entity.update(cx, |this, cx| {
                if !this.picking(ticket) {
                    return;
                }
                match result {
                    Ok(Some(files)) => {
                        let picker = this.picker.as_mut().unwrap();
                        picker.opened = Instant::now();
                        picker.stage = Stage::Review(files);
                        picker.primary = false;
                    }
                    Ok(None) => this.cancel_picker(),
                    Err(problem) => {
                        this.cancel_picker();
                        this.tell(problem);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prepare_files(&mut self, ticket: u64, files: FileSelection, cx: &mut Cx) {
        let worker = cx.background_executor().clone();
        cx.spawn(async move |entity, cx| {
            let prepared = worker.spawn(async move { files.prepare() }).await;
            let _ = entity.update(cx, |this, cx| {
                if !this.picking(ticket) {
                    return;
                }
                match prepared {
                    Ok(ready) => {
                        this.picker = None;
                        if !this.page_mut().unwrap().answer_upload(ticket, Some(ready)) {
                            this.tell("The page stopped waiting for the files.");
                        }
                    }
                    Err(error) => {
                        this.cancel_picker();
                        this.tell(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Picker, Stage};
    #[test]
    fn only_a_settled_prompt_or_review_can_advance() {
        let mut p = Picker {
            tab: String::new(),
            ticket: 1,
            stage: Stage::Requested,
            primary: false,
            opened: Instant::now(),
        };
        assert!(!p.can_share());
        p.opened -= Duration::from_secs(1);
        assert!(p.can_share());
        p.stage = Stage::Choosing;
        assert!(!p.can_share());
        p.stage = Stage::Preparing(1);
        assert!(!p.can_share());
    }
}
