//! Website text and the security origin are separate UI elements. Refuse
//! prompts whose full message or initial value cannot be displayed safely.
use super::{parse_web, unsafe_text};

/// Only a full HTTP(S) URL supplied by the engine can label a page dialog.
/// Use an ASCII host, an explicit scheme and the non-default port if present.
pub fn dialog_origin(url: &str) -> Option<String> {
    let origin = parse_web(url)?.origin().ascii_serialization();
    (origin.len() <= 300).then_some(origin)
}

pub fn dialog_message(message: &str) -> bool {
    message.len() <= 4096
        && message.split('\n').take(13).count() <= 12
        && !message.chars().any(|ch| ch != '\n' && unsafe_text(ch))
}

pub fn dialog_value(value: &str) -> bool {
    value.len() <= 4096 && !value.chars().any(unsafe_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_web_origin_can_name_a_page_dialog() {
        for (page, expected) in [
            (
                "https://BÜCHER.example:443/a#b",
                "https://xn--bcher-kva.example",
            ),
            ("http://[::1]:8000/page", "http://[::1]:8000"),
            (
                "https://lake.example:444/path?private",
                "https://lake.example:444",
            ),
        ] {
            assert_eq!(dialog_origin(page).as_deref(), Some(expected));
        }
        for page in [
            "file:///tmp/test",
            "data:,ok",
            "https://user@lake.example",
            "https://x/\u{202e}",
            "about:blank",
            "https://example.com@evil.test",
        ] {
            assert_eq!(dialog_origin(page), None);
        }
    }

    #[test]
    fn dialog_text_may_include_line_breaks_but_no_hidden_direction_override() {
        assert!(dialog_message("Delete?\nThis copy will disappear."));
        assert!(dialog_message("💬".repeat(1024).as_str()));
        assert!(dialog_value(""));
        assert!(!dialog_value("a\nb"));
        assert!(!dialog_message(&"\n".repeat(12)));
        for value in [
            "a\u{0}b",
            "abc\u{202e}def",
            "rust\u{2067}browser",
            &"💬".repeat(1025),
        ] {
            assert!(!dialog_value(value));
            assert!(!dialog_message(value));
        }
    }
}
