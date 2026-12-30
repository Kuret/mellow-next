//! The iOS bindings share the desktop WebKit filter compiler. Look up the
//! native list by content first so a warm launch never expands the JSON.

#[uniffi::export]
pub fn webkit_filter_id() -> String {
    format!("mellow-{}", mellow_blocking::WEBKIT_FILTER_ID)
}

#[uniffi::export]
pub fn webkit_request_rules() -> Option<String> {
    String::from_utf8(mellow_blocking::webkit_rules().ok()?).ok()
}

#[uniffi::export]
pub fn webkit_cosmetic_style(url: String) -> Option<String> {
    mellow_blocking::cosmetic_stylesheet(&url)
}
