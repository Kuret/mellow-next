//! Reject a downgrade before updating uBO or clearing native session files.
//! Firefox's own check runs later and can prompt in a hidden window.
use super::{existing, plain, resources};
use anyhow::{Context, Result, ensure};
use mellow_surface::engine_release;
use std::fs;
use std::io::Read;
use std::path::Path;

const LIMIT: u64 = 64 * 1024;
const UNREADABLE: &str = "Couldn’t check the Gecko version for this site data. Choose another engine or check the profile files.";

fn read(path: &Path, group: &[u8], key: &[u8]) -> Result<Option<[u32; 4]>> {
    let Some(meta) = existing(path)? else {
        return Ok(None);
    };
    ensure!(meta.is_file() && plain(&meta) && meta.len() <= LIMIT);
    let mut contents = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut contents)?;
    ensure!(contents.len() as u64 == meta.len());
    // Paths elsewhere in compatibility.ini may use the local code page.
    let mut in_section = false;
    let mut version = None;
    for line in contents.split(|&b| b == b'\n') {
        let line = line.trim_ascii();
        if line.starts_with(b"[") {
            in_section = line == group;
        } else if in_section && let Some(value) = line.strip_prefix(key) {
            ensure!(version.is_none());
            let raw = std::str::from_utf8(value)?;
            // LastVersion appends the two build IDs after an underscore.
            let release = if key == b"LastVersion=" {
                raw.split_once('_').map_or(raw, |(number, _)| number)
            } else {
                raw
            };
            version = Some(engine_release(release).context("Invalid Gecko release")?);
        }
    }
    version.context("Missing Gecko release").map(Some)
}

pub(super) fn check(profile: &Path, binary: &Path) -> Result<()> {
    let saved = read(
        &profile.join("compatibility.ini"),
        b"[Compatibility]",
        b"LastVersion=",
    )
    .context(UNREADABLE)?;
    if let Some(saved) = saved {
        let info = resources(binary)?.join("application.ini");
        let current = read(&info, b"[App]", b"Version=")
            .context(UNREADABLE)?
            .context(UNREADABLE)?;
        ensure!(
            saved <= current,
            "This site data needs a newer Gecko version. Update Mellow Next or choose another engine."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe::gecko::Saved;

    #[test]
    fn refuses_older_engines_before_mutating_any_saved_files() -> Result<()> {
        let home = tempfile::tempdir()?;
        let binary = home.path().join("MacOS/firefox");
        let dir = resources(&binary)?;
        fs::create_dir_all(&dir)?;
        let profile = home.path().join("data");
        fs::create_dir(&profile)?;
        let native_session = profile.join("sessionstore.jsonlz4");
        fs::write(&native_session, b"preserve")?;
        let marker = profile.join("compatibility.ini");
        let saved = b"[Compatibility]\r\nLastVersion=162.0.10_123/123\r\nLastPlatformDir=\xff\r\n";
        fs::write(&marker, saved)?;
        let app = dir.join("application.ini");
        assert!(Saved::prepare(&profile, &binary).is_err());
        fs::write(&app, b"[App]\nVersion=162.0.9\n")?;
        let error = Saved::prepare(&profile, &binary).err().unwrap();
        assert!(error.to_string().contains("newer Gecko"));
        assert_eq!(fs::read(&native_session)?, b"preserve");
        assert_eq!(fs::read(&marker)?, saved);
        for release in ["162.0.10", "163.0"] {
            fs::write(&app, format!("[App]\nVersion={release}\n"))?;
            drop(Saved::prepare(&profile, &binary)?);
            assert!(!native_session.exists());
        }
        Ok(())
    }

    #[test]
    fn rejects_damaged_or_ambiguous_version_records() -> Result<()> {
        let home = tempfile::tempdir()?;
        let marker = home.path().join("compatibility.ini");
        for data in [
            "",
            "[Other]\nLastVersion=162.0",
            "[Compatibility]\nLastVersion=broken",
            "[Compatibility]\nLastVersion=162.0\nLastVersion=162.0",
        ] {
            fs::write(&marker, data)?;
            assert!(read(&marker, b"[Compatibility]", b"LastVersion=").is_err());
        }
        fs::write(&marker, vec![b' '; (LIMIT + 1) as usize])?;
        assert!(read(&marker, b"[Compatibility]", b"LastVersion=").is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&marker)?;
            let other = home.path().join("marker");
            fs::write(&other, b"[Compatibility]\nLastVersion=162.0")?;
            std::os::unix::fs::symlink(other, &marker)?;
            assert!(read(&marker, b"[Compatibility]", b"LastVersion=").is_err());
        }
        Ok(())
    }
}
