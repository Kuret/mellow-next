//! Local file selection. The browser controls the root, view, request and
//! numeric slot. A helper can never send the browser a path to open.
use super::{ViewId, dialog_origin};
pub use mellow_address::{MAX_UPLOAD_FILES, UPLOAD_LIMIT, upload_name};
use serde::{Deserialize, Serialize};
use std::{fmt, num::NonZeroU32};

pub type UploadId = NonZeroU32;

pub fn upload_folder(view: ViewId, id: UploadId) -> String {
    format!("{view}-{id}.upload")
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadRequest {
    pub id: UploadId,
    /// The top-level page. Some engines cannot identify a nested caller.
    pub origin: String,
    pub multiple: bool,
}

impl UploadRequest {
    pub fn matches(&self, url: &str) -> bool {
        dialog_origin(url).as_ref() == Some(&self.origin)
    }
}

impl fmt::Debug for UploadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadRequest")
            .field("id", &self.id)
            .field("multiple", &self.multiple)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum UploadEvent {
    Show(UploadRequest),
    Closed { id: UploadId, selected: bool },
}

impl UploadEvent {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Show(request) => request.matches(&request.origin),
            Self::Closed { .. } => true,
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadReply {
    pub id: UploadId,
    /// One basename per slot. An empty list means Cancel.
    pub names: Vec<String>,
}

impl UploadReply {
    pub fn cancel(id: UploadId) -> Self {
        Self { id, names: vec![] }
    }
    pub fn valid(&self) -> bool {
        self.names.len() <= MAX_UPLOAD_FILES && self.names.iter().all(|n| upload_name(n))
    }
    pub fn applies(&self, request: &UploadRequest) -> bool {
        self.id == request.id && (request.multiple || self.names.len() <= 1) && self.valid()
    }
}

impl fmt::Debug for UploadReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadReply")
            .field("id", &self.id)
            .field("count", &self.names.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, ProfileCommand as Command, WebEvent};
    #[test]
    fn only_a_canonical_web_origin_can_name_the_page() {
        let request = UploadRequest {
            id: UploadId::MIN,
            origin: "https://water.example:8443".into(),
            multiple: false,
        };
        assert!(request.matches("https://water.example:8443/path?q=1"));
        assert!(!request.matches("https://water.example/"));
        let event = WebEvent::Upload(UploadEvent::Show(request.clone()));
        assert!(event.valid());
        assert!(!format!("{event:?}").contains("water"));
        for origin in [
            "file:///tmp",
            "https://a.com/",
            "https://name@a.com",
            "https://a.com?test",
        ] {
            assert!(
                !UploadEvent::Show(UploadRequest {
                    origin: origin.into(),
                    ..request.clone()
                })
                .valid()
            );
        }
    }
    #[test]
    fn no_renderer_paths_or_unbounded_lists_cross_the_pipe() {
        let id = UploadId::MIN;
        let request = UploadRequest {
            id,
            origin: "https://water.example".into(),
            multiple: false,
        };
        assert!(UploadReply::cancel(id).applies(&request));
        assert!(!UploadReply::cancel(UploadId::new(2).unwrap()).applies(&request));
        let send = |names| Command::Send {
            id: ViewId::MIN,
            command: Control::Upload(UploadReply { id, names }),
        };
        let choice = send(vec!["blauwe lucht.jpg".into()]);
        let mut bytes = Vec::new();
        choice.write(&mut bytes).unwrap();
        assert_eq!(Command::read(&mut bytes.as_slice()).unwrap(), choice);
        assert!(!format!("{choice:?}").contains("lucht"));
        let two = UploadReply {
            id,
            names: vec!["one.txt".into(), "two.txt".into()],
        };
        assert!(!two.applies(&request));
        assert!(two.applies(&UploadRequest {
            multiple: true,
            ..request
        }));
        for names in [
            vec!["../secret".into()],
            vec!["/tmp/assets".into()],
            vec!["ok".into(); MAX_UPLOAD_FILES + 1],
        ] {
            let cmd = send(names);
            let mut raw = serde_json::to_vec(&cmd).unwrap();
            raw.push(b'\n');
            assert!(Command::read(&mut raw.as_slice()).is_err());
        }
    }
}
