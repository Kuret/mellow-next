//! Local request lifetime. The native picker can take window focus, so
//! keep its request across blur but never across a tab or document change.
use super::*;
use mellow_host::{PreparedUpload, UploadEvent, UploadRequest, UploadTarget};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Selection {
    ticket: u64,
    request: UploadRequest,
    page: String,
}

impl Page {
    pub(super) fn receive_upload(&mut self, event: UploadEvent, protected: bool) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        match event {
            UploadEvent::Show(request)
                if !protected
                    && self.focused == Some(true)
                    && self.upload.is_none()
                    && self.question.is_none()
                    && self.accepts_page_request()
                    && request.matches(&self.document.url) =>
            {
                self.char_key = None;
                self.selection.clear();
                self.hover.clear();
                self.upload = Some(Selection {
                    ticket: NEXT.fetch_add(1, Ordering::Relaxed),
                    request,
                    page: self.document.url.clone(),
                });
            }
            UploadEvent::Show(request) => {
                if let Some(host) = &self.host {
                    host.answer_upload(request.id, None);
                }
            }
            UploadEvent::Closed { id, .. } => {
                if self.upload.as_ref().is_some_and(|p| p.request.id == id) {
                    self.upload = None;
                }
            }
        }
    }

    pub fn pending_upload(&self) -> Option<(u64, &UploadRequest)> {
        let selection = self.upload.as_ref()?;
        (self.accepts_page_request() && self.document.url == selection.page)
            .then_some((selection.ticket, &selection.request))
    }

    pub fn upload_target(&self, ticket: u64) -> Option<UploadTarget> {
        let (live, request) = self.pending_upload()?;
        if ticket != live || self.focused != Some(true) {
            return None;
        }
        self.host.as_ref()?.upload_target(request.id)
    }

    pub fn answer_upload(&mut self, ticket: u64, prepared: Option<PreparedUpload>) -> bool {
        if self.upload.as_ref().is_none_or(|u| u.ticket != ticket) {
            return false;
        }
        let allow = self.focused == Some(true) && self.pending_upload().is_some();
        let selection = self.upload.take().unwrap();
        let Some(host) = &self.host else {
            return false;
        };
        let id = selection.request.id;
        if allow && prepared.is_some() && host.answer_upload(id, prepared) {
            return true;
        }
        host.answer_upload(id, None);
        false
    }

    pub(super) fn cancel_upload(&mut self) {
        if let Some(upload) = self.upload.take()
            && let Some(host) = &self.host
        {
            host.answer_upload(upload.request.id, None);
        }
    }
}
