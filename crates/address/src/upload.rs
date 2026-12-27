//! Local file selection. Preserve the chosen name exactly or decline it.
//! One component must have the same meaning on every supported filesystem.
use crate::unsafe_text;

pub const MAX_UPLOAD_FILES: usize = 16;
pub const UPLOAD_LIMIT: u64 = 256 * 1024 * 1024;

pub fn upload_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 200
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.chars().any(|c| {
            unsafe_text(c)
                || matches!(
                    c,
                    '/' | '\\'
                        | ':'
                        | '?'
                        | '*'
                        | '"'
                        | '<'
                        | '>'
                        | '|'
                        | '\u{200b}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{feff}'
                )
        })
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].into_iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_names_round_trip_without_path_or_display_aliases() {
        for name in [
            "Misty lake (2).JPG",
            "düne ☁️.txt",
            "波.pdf",
            "archive.tar.gz",
            "README",
            "compass.gpx",
            "mountain #1 & #2 (final).zip",
        ] {
            assert!(upload_name(name), "{name:?}");
        }
        for name in [
            "",
            ".",
            "..",
            ".env",
            " foo",
            "foo.",
            "foo ",
            "foo\nbar",
            "secret/db",
            "a\\b",
            "C:x",
            "a:stream",
            "user?*",
            "a\u{202e}txt",
            "x\u{feff}x",
            "CoN.pdf",
            "con .txt",
            "COM2.tar.gz",
            "LPT².zip",
            "conout$",
            &"é".repeat(101),
        ] {
            assert!(!upload_name(name), "{name:?}");
        }
    }
}
