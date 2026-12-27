//! Local validation for the native document pickers. No session state,
//! filenames, paths or access grants go over the sync connection.
use mellow_address::{MAX_UPLOAD_FILES, UPLOAD_LIMIT, dialog_origin, upload_name};

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct UploadPolicy {
    pub max_files: u32,
    pub max_bytes: u64,
}

#[uniffi::export]
pub fn upload_policy() -> UploadPolicy {
    UploadPolicy {
        max_files: MAX_UPLOAD_FILES as u32,
        max_bytes: UPLOAD_LIMIT,
    }
}

#[uniffi::export]
pub fn valid_upload_name(name: String) -> bool {
    upload_name(&name)
}

#[uniffi::export]
pub fn upload_origin(page: String) -> Option<String> {
    dialog_origin(&page)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_reviews_match_the_desktop_limits() {
        let limits = upload_policy();
        assert_eq!(limits.max_files, 16);
        assert_eq!(limits.max_bytes, 256 * 1024 * 1024);
        assert!(valid_upload_name("Mt. 雪.png".into()));
        assert!(!valid_upload_name("../cover.png".into()));
        assert_eq!(
            upload_origin("https://lake.example:8080/submit?q=private".into()).as_deref(),
            Some("https://lake.example:8080")
        );
        assert_eq!(upload_origin("file:///notes".into()), None);
    }
}
