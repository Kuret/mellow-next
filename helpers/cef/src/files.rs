//! The preview doesn't expose a system file picker, media devices,
//! or permission grants. Denials must work without a visible native window.
use super::{State, WebEvent};
use cef::*;
use std::sync::Arc;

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
