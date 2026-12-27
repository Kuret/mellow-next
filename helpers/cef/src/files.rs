//! System permissions stay denied. A file input can ask the browser
//! for local copies. It never opens a native picker on the helper thread.
use super::{State, WebEvent};
use cef::*;
use mellow_surface::{
    UploadEvent as Event, UploadId, UploadReply, UploadRequest, dialog_origin, upload_folder,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

wrap_permission_handler! {
    pub(super) struct Permissions {
        state: Arc<State>,
    }
    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _origin: Option<&CefString>,
            _permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            self.state.emit(WebEvent::Refused);
            1
        }
        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _id: u64,
            _origin: Option<&CefString>,
            _permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            self.state.emit(WebEvent::Refused);
            1
        }
    }
}
#[derive(Default)]
pub(super) struct Inbox {
    next: u32,
    hidden: bool,
    activation: Option<Instant>,
    pending: Option<Pending>,
}

struct Pending {
    request: UploadRequest,
    page: String,
    callback: FileDialogCallback,
    since: Instant,
}

fn document(browser: &Browser) -> Option<String> {
    // CEF has no initiating-frame parameter on this callback. Refuse
    // subframe focus and never label the request as a verified principal.
    let frame = browser.focused_frame()?;
    if frame.is_main() == 0 || frame.is_valid() == 0 {
        return None;
    }
    Some(CefString::from(&frame.url()).to_string())
}

impl State {
    fn request_files(
        &self,
        browser: &Browser,
        mode: FileDialogMode,
        callback: &FileDialogCallback,
    ) -> Option<()> {
        if !self.web || self.output.id.is_none() || self.tools.is_some() {
            return None;
        }
        let multiple = match mode {
            FileDialogMode::OPEN => false,
            FileDialogMode::OPEN_MULTIPLE => true,
            _ => return None,
        };
        let page = document(browser)?;
        let origin = dialog_origin(&page)?;
        let mut inbox = self.files.lock().unwrap();
        if inbox.hidden
            || inbox.pending.is_some()
            || inbox.activation.take()?.elapsed() > Duration::from_secs(3)
        {
            return None;
        }
        let id = UploadId::new(inbox.next.checked_add(1)?)?;
        inbox.next = id.get();
        let request = UploadRequest {
            id,
            origin,
            multiple,
        };
        inbox.pending = Some(Pending {
            request: request.clone(),
            page,
            callback: callback.clone(),
            since: Instant::now(),
        });
        drop(inbox);
        self.emit(WebEvent::Upload(Event::Show(request)));
        Some(())
    }

    fn picked(&self, reply: &UploadReply) -> Option<CefStringList> {
        if reply.names.is_empty() {
            return None;
        }
        let path = PathBuf::from(std::env::var_os("MELLOW_HOST_HOME")?)
            .join("transfers")
            .join(upload_folder(self.output.id?, reply.id));
        if !path.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        let mut paths = CefStringList::new();
        for (i, name) in reply.names.iter().enumerate() {
            let item = path.join(i.to_string());
            if !item.symlink_metadata().ok()?.is_dir() {
                return None;
            }
            let file = item.join(name);
            if !file.symlink_metadata().ok()?.is_file() || !paths.append(file.to_str()?) {
                return None;
            }
        }
        Some(paths)
    }

    pub(super) fn answer_files(&self, browser: &Browser, reply: UploadReply) {
        let page = document(browser);
        let mut inbox = self.files.lock().unwrap();
        let Some(pending) = inbox.pending.as_ref() else {
            return;
        };
        if pending.request.id != reply.id {
            return;
        }
        let pending = inbox.pending.take().unwrap();
        let live = !inbox.hidden
            && pending.since.elapsed() < Duration::from_secs(180)
            && page.as_ref() == Some(&pending.page)
            && reply.applies(&pending.request);
        drop(inbox);
        let mut choices = if live { self.picked(&reply) } else { None };
        self.emit(WebEvent::Upload(Event::Closed {
            id: reply.id,
            selected: choices.is_some(),
        }));
        if choices.is_some() {
            self.emit(WebEvent::Edited);
            pending.callback.cont(choices.as_mut());
        } else {
            pending.callback.cancel();
        }
    }

    pub(super) fn file_input(&self) {
        let mut inbox = self.files.lock().unwrap();
        if !inbox.hidden && inbox.pending.is_none() {
            inbox.activation = Some(Instant::now());
        }
    }

    pub(super) fn hide_files(&self, hidden: bool) {
        self.files.lock().unwrap().hidden = hidden;
        if hidden {
            self.reset_files();
        }
    }

    pub(super) fn reset_files(&self) {
        let mut inbox = self.files.lock().unwrap();
        inbox.activation = None;
        let pending = inbox.pending.take();
        drop(inbox);
        if let Some(pending) = pending {
            self.emit(WebEvent::Upload(Event::Closed {
                id: pending.request.id,
                selected: false,
            }));
            pending.callback.cancel();
        }
    }

    pub(super) fn expire_files(&self) {
        if self
            .files
            .lock()
            .unwrap()
            .pending
            .as_ref()
            .is_some_and(|p| p.since.elapsed() >= Duration::from_secs(180))
        {
            self.reset_files();
        }
    }
}

wrap_dialog_handler! {
    pub(super) struct Files {
        state: Arc<State>,
    }
    impl DialogHandler {
        fn on_file_dialog(
            &self,
            browser: Option<&mut Browser>,
            mode: FileDialogMode,
            _title: Option<&CefString>,
            _path: Option<&CefString>,
            _filters: Option<&mut CefStringList>,
            _extensions: Option<&mut CefStringList>,
            _descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> i32 {
            if let Some(callback) = callback
                && browser.and_then(|b| self.state.request_files(b, mode, callback)).is_none()
            {
                callback.cancel();
                self.state.emit(WebEvent::Refused);
            }
            1
        }
    }
}
