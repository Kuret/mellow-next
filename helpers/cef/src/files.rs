//! The preview doesn't expose a system file picker, media devices, downloads,
//! or permission grants. Denials must work without a visible native window.
use super::{State, WebEvent};
use cef::*;
use std::sync::Arc;

wrap_download_handler! {
    pub(super) struct Downloads {
        state: Arc<State>,
    }
    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _method: Option<&CefString>,
        ) -> i32 {
            self.state.emit(WebEvent::Refused);
            0
        }
        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _item: Option<&mut DownloadItem>,
            _name: Option<&CefString>,
            _callback: Option<&mut BeforeDownloadCallback>,
        ) -> i32 {
            0
        }
    }
}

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

wrap_dialog_handler! {
    pub(super) struct Files {
        state: Arc<State>,
    }
    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _path: Option<&CefString>,
            _filters: Option<&mut CefStringList>,
            _extensions: Option<&mut CefStringList>,
            _descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> i32 {
            if let Some(callback) = callback {
                callback.cancel();
            }
            self.state.emit(WebEvent::Refused);
            1
        }
    }
}

wrap_jsdialog_handler! {
    pub(super) struct Dialogs;
    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            _origin: Option<&CefString>,
            _kind: JsdialogType,
            _message: Option<&CefString>,
            _default: Option<&CefString>,
            _callback: Option<&mut JsdialogCallback>,
            suppress: Option<&mut i32>,
        ) -> i32 {
            if let Some(suppress) = suppress {
                *suppress = 1;
            }
            0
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
