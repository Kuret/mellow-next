//! Local dialogs expire with a document. The engine's numbering restarts
//! in each new view. Give every button a shell-wide identity as well.
use super::*;
use mellow_host::{DialogEvent, DialogReply, PageDialog};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Question {
    ticket: u64,
    request: PageDialog,
}

impl Page {
    fn accepts_dialog(&self, request: &PageDialog) -> bool {
        self.visible
            && self.focused
            && !self.preview
            && self.failure.is_none()
            && self.panel == BlockerPanel::Closed
            && self.host.is_some()
            && !self.document.detached()
            && self.document.has_committed()
            && request.matches(&self.document.url)
    }

    pub(super) fn receive_dialog(&mut self, event: DialogEvent, protected: bool) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        match event {
            DialogEvent::Show(request)
                if !protected && self.question.is_none() && self.accepts_dialog(&request) =>
            {
                self.char_key = None;
                self.selection.clear();
                self.hover.clear();
                self.health.pause();
                self.question = Some(Question {
                    ticket: NEXT.fetch_add(1, Ordering::Relaxed),
                    request,
                });
            }
            DialogEvent::Show(request) => {
                if let Some(host) = &self.host {
                    host.answer_dialog(DialogReply::dismiss(request.id));
                }
            }
            DialogEvent::Closed(id) => {
                if self.question.as_ref().is_some_and(|q| q.request.id == id) {
                    self.question = None;
                }
            }
        }
    }

    pub fn pending_dialog(&self) -> Option<(u64, &PageDialog)> {
        let q = self.question.as_ref()?;
        self.accepts_dialog(&q.request)
            .then_some((q.ticket, &q.request))
    }

    pub fn answer_dialog(&mut self, ticket: u64, value: Option<String>) {
        if self.question.as_ref().is_none_or(|q| q.ticket != ticket) {
            return;
        }
        let q = self.question.take().unwrap();
        let reply = DialogReply {
            id: q.request.id,
            value,
        };
        if let Some(host) = self.host.as_ref() {
            if self.accepts_dialog(&q.request) && reply.applies(q.request.id, q.request.kind) {
                host.answer_dialog(reply);
            } else {
                host.answer_dialog(DialogReply::dismiss(q.request.id));
            }
        }
    }

    pub(super) fn cancel_dialog(&mut self) {
        if let Some(q) = self.question.take()
            && let Some(host) = &self.host
        {
            host.answer_dialog(DialogReply::dismiss(q.request.id));
        }
    }
}
