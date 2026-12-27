//! Presentation data only. Dialogs and replies never enter a session record.
use mellow_address::{dialog_message, dialog_origin, dialog_value};

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DialogText {
    pub origin: String,
    pub message: String,
    pub initial: String,
}

#[uniffi::export]
pub fn page_dialog(
    page: String,
    source: String,
    message: String,
    initial: String,
) -> Option<DialogText> {
    let origin = dialog_origin(&source)?;
    if dialog_origin(&page)? != origin || message.len() > 8192 || !dialog_value(&initial) {
        return None;
    }
    let message = message
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', " ");
    dialog_message(&message).then_some(DialogText {
        origin,
        message,
        initial,
    })
}

#[uniffi::export]
pub fn valid_page_reply(value: String) -> bool {
    dialog_value(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dialog_title_requires_the_active_origin() {
        let show = |source: &str| {
            page_dialog(
                "https://lake.example:8443/path".into(),
                source.into(),
                "First\r\nSecond".into(),
                "name".into(),
            )
        };
        let shown = show("https://lake.example:8443/different").unwrap();
        assert_eq!(shown.origin, "https://lake.example:8443");
        assert_eq!(shown.message, "First\nSecond");
        assert_eq!(shown.initial, "name");
        for site in [
            "https://lake.example/",
            "http://lake.example:8443",
            "https://lake.example@elsewhere:8443",
            "file:///tmp/one",
            "https://sub.lake.example:8443",
        ] {
            assert!(show(site).is_none());
        }
        assert!(valid_page_reply("".into()));
        assert!(!valid_page_reply("x".repeat(4097)));
    }
}
