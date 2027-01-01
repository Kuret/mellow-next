//! What a list says about itself. Everything here is somebody else's text.
use crate::catalog::HOURS;

/// Lines that hold a rule, whether or not a blocker understands it.
pub(crate) fn rules(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| {
        let comment = match line.as_bytes() {
            [] | [b'!', ..] => true,
            [b'[', ..] => line.ends_with(']'),
            // A comment in a hosts file. `##` and `#@#` start cosmetic rules.
            [b'#'] | [b'#', b' ' | b'\t', ..] => true,
            [b'#', rest @ ..] => rest.iter().all(|c| *c == b'#'),
            _ => false,
        };
        !comment
    })
}

/// A field such as `! Title: Example` from the first lines.
pub(crate) fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().take(60).find_map(|line| {
        let line = line.trim_start().strip_prefix(['!', '#'])?;
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        (key.trim().eq_ignore_ascii_case(name) && !value.is_empty()).then_some(value)
    })
}

/// One line for a screen, without characters that change its direction.
pub(crate) fn line(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|c| !mellow_address::unsafe_text(*c))
        .take(limit)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `! Expires: 4 days (update frequency)`, within the allowed range.
pub(crate) fn expires(text: &str) -> Option<u32> {
    let value = field(text, "Expires")?;
    let digits = value.find(|c: char| !c.is_ascii_digit())?;
    let count: u32 = value[..digits].parse().ok()?;
    let unit = value[digits..].trim_start().to_ascii_lowercase();
    let hours = if unit.starts_with('h') {
        count
    } else if unit.starts_with('d') {
        count.saturating_mul(24)
    } else {
        return None;
    };
    Some(hours.clamp(*HOURS.start(), *HOURS.end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_rules_and_not_comments() {
        let text = "[Adblock Plus 2.0]\n! Title: A\n\n# hosts comment\n#\n####\n!#if x\n\
                    ||ad.test^\n##.ad\n#@#.ad\n127.0.0.1 ad.test\n###id\n[href^=\"x\"]{}";
        assert_eq!(
            rules(text).collect::<Vec<_>>(),
            [
                "||ad.test^",
                "##.ad",
                "#@#.ad",
                "127.0.0.1 ad.test",
                "###id",
                "[href^=\"x\"]{}"
            ]
        );
    }

    #[test]
    fn reads_the_header() {
        for (text, hours) in [
            ("! Expires: 4 days (update frequency)", Some(96)),
            ("! Expires: 12 hours", Some(12)),
            ("! Expires: 1 hours", Some(8)),
            ("! Expires: 29 days", Some(336)),
            ("# expires: 3d", Some(72)),
            ("! Expires: 99999999999 days", None),
            ("! Expires: soon", None),
            ("! Expires: 5", None),
            ("||ad.test^", None),
        ] {
            assert_eq!(expires(text), hours, "{text}");
        }
        assert_eq!(field("! Title: A: b \n", "Title"), Some("A: b"));
        assert_eq!(field("! Title:\n! Title: B", "Title"), Some("B"));
        assert_eq!(line("A\u{202e}B\u{7}\n", 80), "AB");
        assert_eq!(line(&"x".repeat(900), 80).len(), 80);
    }
}
