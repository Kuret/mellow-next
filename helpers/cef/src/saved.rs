//! CEF may omit Chrome's Last Version file. Keep a separate high-water
//! mark under the existing exclusive profile lease. Never ask an older
//! Chromium to open the store just to learn its version.
use anyhow::{Context, Result, ensure};
use mellow_surface::engine_release;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

const MARKER: &str = "Mellow Chromium Version";

fn read(path: &Path) -> Result<Option<[u32; 4]>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE: u32 = 0x400;
        ensure!(meta.file_attributes() & REPARSE == 0);
    }
    ensure!(meta.is_file() && !meta.is_symlink() && meta.len() <= 64);
    let mut value = String::new();
    fs::File::open(path)?.take(65).read_to_string(&mut value)?;
    ensure!(value.len() as u64 == meta.len());
    let release =
        engine_release(value.trim_end_matches(['\r', '\n'])).context("Invalid Chromium release")?;
    Ok(Some(release))
}

/// False means the profile belongs to a newer version. A read or write
/// error leaves the current store closed as well.
pub(super) fn admit(root: &Path, version: &str) -> Result<bool> {
    let current = engine_release(version).context("Invalid Chromium version")?;
    let marker = root.join(MARKER);
    let saved = read(&marker)?;
    let legacy = read(&root.join("Last Version"))?;
    if saved.max(legacy).is_some_and(|last| current < last) {
        return Ok(false);
    }
    if saved != Some(current) {
        // A crash cannot leave a half-written marker in place of a good
        // one. Record the version *before* opening any cookie databases.
        let mut next = tempfile::NamedTempFile::new_in(root)?;
        writeln!(next, "{version}")?;
        next.as_file().sync_all()?;
        next.persist(marker)?;
        #[cfg(unix)]
        fs::File::open(root)?.sync_all()?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    const OLD: &str = "158.0.8127.89";
    const NEW: &str = "158.0.8127.108";

    #[test]
    fn upgrading_sets_a_floor_for_this_store_alone() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let other = tempfile::tempdir()?;
        assert!(admit(root, OLD)?);
        assert!(admit(root, NEW)?);
        assert!(admit(root, NEW)?);
        assert!(!admit(root, OLD)?);
        assert!(admit(other.path(), OLD)?);
        assert_eq!(fs::read_to_string(root.join(MARKER))?, format!("{NEW}\n"));
        Ok(())
    }

    #[test]
    fn a_newer_native_marker_also_stops_a_downgrade() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        fs::write(root.join("Last Version"), format!("{NEW}\r\n"))?;
        assert!(!admit(root, OLD)?);
        assert!(!root.join(MARKER).exists());
        assert!(admit(root, NEW)?);
        fs::write(root.join("Last Version"), OLD)?;
        assert!(!admit(root, OLD)?);
        Ok(())
    }

    #[test]
    fn never_replace_an_unreadable_or_substituted_marker() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let marker = root.join(MARKER);
        for bad in ["", "???", "123", "158.0\n0.0", &"5".repeat(65)] {
            fs::write(&marker, bad)?;
            assert!(admit(root, NEW).is_err());
            assert_eq!(fs::read_to_string(&marker)?, bad);
        }
        fs::remove_file(&marker)?;
        fs::create_dir(&marker)?;
        assert!(admit(root, NEW).is_err());
        #[cfg(unix)]
        {
            fs::remove_dir(&marker)?;
            let other = root.join("other");
            fs::write(&other, OLD)?;
            std::os::unix::fs::symlink(&other, &marker)?;
            assert!(admit(root, NEW).is_err());
            assert!(marker.is_symlink());
            assert_eq!(fs::read_to_string(other)?, OLD);
        }
        Ok(())
    }
}
