//! Treat a server's suggested filename as a label. It cannot supply a
//! directory, alternate stream, hidden dotfile or executable suffix.
pub const DOWNLOAD_LIMIT: u64 = 512 * 1024 * 1024;

pub fn download_name(label: &str) -> String {
    let name = label.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let lower = extension.to_ascii_lowercase();
    let ext = match lower.as_str() {
        "txt" | "csv" | "tsv" | "md" | "log" | "json" | "jsonlz4" | "xml" | "pdf" | "epub"
        | "rtf" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "zip" | "tar" | "gz"
        | "bz2" | "xz" | "7z" | "rar" | "zst" | "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp"
        | "tif" | "tiff" | "heic" | "avif" | "mp3" | "mp4" | "m4a" | "m4v" | "flac" | "mov"
        | "webm" | "wav" | "ogg" | "mkv" | "srt" | "vtt" | "bin" => lower.as_str(),
        _ => "bin",
    };
    let mut clean = String::new();
    let mut space = false;
    for ch in stem.chars() {
        if ch.is_alphabetic() || ch.is_ascii_digit() || matches!(ch, '-' | '_' | '(' | ')') {
            if clean.is_empty() && ch == '-' {
                continue;
            }
            if clean.len() + ch.len_utf8() + usize::from(space) > 116 {
                break;
            }
            if space && !clean.is_empty() {
                clean.push(' ');
            }
            space = false;
            clean.push(ch);
        } else {
            space = true;
        }
    }
    let reserved = matches!(
        clean.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM"
            | "LPT"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if clean.is_empty() || reserved {
        clean = "download".to_owned();
    }
    format!("{clean}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_an_ordinary_name_without_directory_components() {
        for (src, want) in [
            ("../archief/Winter 2026.PDF", "Winter 2026.pdf"),
            (r"\\example\drop\湖.jpg", "湖.jpg"),
            ("zen-sessions.jsonlz4", "zen-sessions.jsonlz4"),
            ("document (2).txt", "document (2).txt"),
            ("sneeuw.2.zip", "sneeuw 2.zip"),
            ("/tmp/.secret", "download.bin"),
            ("", "download.bin"),
        ] {
            assert_eq!(download_name(src), want);
        }
    }

    #[test]
    fn strips_device_names_streams_and_active_extensions() {
        for name in [
            "CON.pdf",
            "con .txt",
            "COM9.zip",
            "LPT¹.png",
            "NUL.txt",
            "aux.jpg",
            "PRN.json",
        ] {
            assert!(download_name(name).starts_with("download."));
        }
        for name in [
            r"C:\report.txt:evil.exe",
            "photo\u{202e}gnp.lnk",
            ".hidden.desktop",
            "test.app",
            "data.csv:evil",
            "test.js",
            "page.html",
            "test.CmD",
            "safe.pdf\u{200b}",
            "text.url.",
        ] {
            let value = download_name(name);
            assert!(value.ends_with(".bin"), "{name}");
            assert_eq!(value.matches('.').count(), 1);
            assert!(!value.chars().any(super::super::unsafe_text));
            assert_eq!(download_name(&value), value);
        }
    }

    #[test]
    fn bounds_long_unicode_names_at_a_character_boundary() {
        let file = download_name(&format!("{}.txt", "冬".repeat(9000)));
        assert!(file.ends_with(".txt"));
        assert!(file.len() <= 120);
        assert!(file.starts_with('冬'));
    }
}
