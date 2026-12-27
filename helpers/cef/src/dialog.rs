//! Modeless JavaScript dialogs. Hold the callback on the CEF UI thread.
//! Never call Continue while holding the inbox lock, since CEF calls
//! OnResetDialogState synchronously when the answer is delivered.
use super::{State, WebEvent};
use cef::*;
use mellow_surface::{DialogEvent, DialogId, DialogKind, DialogReply, PageDialog, dialog_origin};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Inbox {
    next: u32,
    hidden: bool,
    budget: u8,
    pending: Option<Pending>,
}

struct Pending {
    id: DialogId,
    kind: DialogKind,
    origin: String,
    since: Instant,
    callback: JsdialogCallback,
}

fn origin(browser: &Browser) -> Option<String> {
    dialog_origin(&CefString::from(&browser.main_frame()?.url()).to_string())
}

impl State {
    fn show_dialog(&self, mut dialog: PageDialog, callback: &JsdialogCallback) -> bool {
        if !self.web || self.output.id.is_none() || self.tools.is_some() || !dialog.valid() {
            return false;
        }
        let mut inbox = self.dialogs.lock().unwrap();
        if inbox.hidden || inbox.pending.is_some() || inbox.budget >= 3 {
            return false;
        }
        let Some(id) = inbox.next.checked_add(1).and_then(DialogId::new) else {
            return false;
        };
        inbox.next = id.get();
        inbox.budget += 1;
        dialog.id = id;
        inbox.pending = Some(Pending {
            id,
            kind: dialog.kind,
            origin: dialog.origin.clone(),
            since: Instant::now(),
            callback: callback.clone(),
        });
        drop(inbox);
        self.emit(WebEvent::Dialog(DialogEvent::Show(dialog)));
        true
    }

    pub(super) fn answer_dialog(&self, browser: &Browser, reply: DialogReply) {
        let current = origin(browser);
        let mut inbox = self.dialogs.lock().unwrap();
        let Some(pending) = inbox.pending.as_ref() else {
            return;
        };
        if !reply.applies(pending.id, pending.kind) {
            return;
        }
        let accepted =
            reply.value.is_some() && !inbox.hidden && current.as_ref() == Some(&pending.origin);
        if !accepted {
            inbox.budget = 3;
        }
        let pending = inbox.pending.take().unwrap();
        drop(inbox);
        self.emit(WebEvent::Dialog(DialogEvent::Closed(pending.id)));
        if accepted {
            pending
                .callback
                .cont(1, reply.value.as_deref().map(CefString::from).as_ref());
        } else {
            pending.callback.cont(0, None);
        }
    }

    pub(super) fn reset_dialog(&self) {
        let pending = self.dialogs.lock().unwrap().pending.take();
        if let Some(pending) = pending {
            self.emit(WebEvent::Dialog(DialogEvent::Closed(pending.id)));
            pending.callback.cont(0, None);
        }
    }

    pub(super) fn dialog_input(&self) {
        let mut inbox = self.dialogs.lock().unwrap();
        if !inbox.hidden && inbox.pending.is_none() {
            inbox.budget = 0;
        }
    }

    pub(super) fn hide_dialogs(&self, hidden: bool) {
        self.dialogs.lock().unwrap().hidden = hidden;
        if hidden {
            self.reset_dialog();
        }
    }

    pub(super) fn expire_dialog(&self) {
        if self
            .dialogs
            .lock()
            .unwrap()
            .pending
            .as_ref()
            .is_some_and(|p| p.since.elapsed() > Duration::from_secs(90))
        {
            self.reset_dialog();
        }
    }
}

wrap_jsdialog_handler! {
    pub(super) struct Dialogs {
        state: Arc<State>,
    }
    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            browser: Option<&mut Browser>,
            url: Option<&CefString>,
            kind: JsdialogType,
            message: Option<&CefString>,
            initial: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress: Option<&mut i32>,
        ) -> i32 {
            let Some(suppress)=suppress else {return 0};
            *suppress=1;
            let (Some(browser),Some(url),Some(callback))=(browser,url,callback) else {return 0};
            let Some(source)=dialog_origin(&url.to_string()) else {return 0};
            if origin(browser).as_ref()!=Some(&source) {
                return 0;
            }
            let kind=match kind {
                JsdialogType::ALERT=>DialogKind::Alert,
                JsdialogType::CONFIRM=>DialogKind::Confirm,
                JsdialogType::PROMPT=>DialogKind::Prompt,
                _=>return 0,
            };
            let dialog=PageDialog{
                id:DialogId::MIN,
                kind,
                origin:source,
                message: message.map(ToString::to_string).unwrap_or_default().replace("\r\n","\n").replace('\r',"\n").replace('\t'," "),
                initial: initial.map(ToString::to_string).unwrap_or_default(),
            };
            if self.state.show_dialog(dialog,callback){
                *suppress=0;
                return 1;
            }
            0
        }

        fn on_reset_dialog_state(&self,_browser:Option<&mut Browser>) {
            self.state.reset_dialog();
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message: Option<&CefString>,
            _reload: i32,
            callback: Option<&mut JsdialogCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cont(1, None);
            }
            1
        }
    }
}
