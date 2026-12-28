use super::*;
use std::io::{Seek, SeekFrom};

fn source() -> File {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"shore").unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file
}
const URL: &str = "https://water.example/private?ticket=redacted#secret";

#[test]
fn rejects_stale_receipts_or_cancellation_without_partial_files() {
    let root = tempfile::tempdir().unwrap();
    let attempt = |bytes, url, cancel| {
        save(
            source(),
            bytes,
            url,
            "map.txt",
            Some(root.path().to_owned()),
            &AtomicBool::new(cancel),
        )
    };
    assert!(matches!(attempt(6, URL, false), Err(SaveError::Changed)));
    assert!(matches!(
        attempt(5, "file:///x", false),
        Err(SaveError::Changed)
    ));
    assert!(matches!(attempt(5, URL, true), Err(SaveError::Cancelled)));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn save_never_replaces_files_or_leaves_a_pending_copy() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("map.txt"), b"keep")?;
    let write = || {
        save(
            source(),
            5,
            URL,
            "../map.txt",
            Some(root.path().to_owned()),
            &AtomicBool::new(false),
        )
    };
    let path = write()?;
    assert_eq!(fs::read(root.path().join("map.txt"))?, b"keep");
    assert_eq!(path, root.path().join("map (2).txt"));
    assert_eq!(fs::read(&path)?, b"shore");
    assert_eq!(write()?, root.path().join("map (3).txt"));
    assert_eq!(fs::read_dir(root.path())?.count(), 3);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o177, 0);
        let mut value = [0u8; 256];
        let len = rustix::fs::getxattr(&path, "user.xdg.origin.url", &mut value[..]).unwrap();
        assert_eq!(&value[..len], b"https://water.example");
    }
    Ok(())
}

#[test]
fn existing_names_are_preserved_by_the_atomic_publish_step() -> Result<()> {
    let root = tempfile::tempdir()?;
    let staging = tempfile::tempdir_in(root.path())?;
    fs::write(root.path().join("map.txt"), b"mine")?;
    let mut temporary = tempfile::NamedTempFile::new_in(&staging)?;
    temporary.write_all(b"new")?;
    let file = publish(
        temporary.into_temp_path(),
        root.path(),
        "map.txt",
        &AtomicBool::new(false),
    )?;
    assert_eq!(file, root.path().join("map (2).txt"));
    assert_eq!(fs::read(root.path().join("map.txt"))?, b"mine");
    assert_eq!(fs::read(file)?, b"new");
    assert_eq!(fs::read_dir(staging.path())?.count(), 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn parallel_receipts_skip_a_symlink_and_keep_every_copy() -> Result<()> {
    let root = tempfile::tempdir()?;
    let target = root.path().join("original");
    fs::write(&target, b"keep")?;
    std::os::unix::fs::symlink(&target, root.path().join("map.txt"))?;
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                save(
                    source(),
                    5,
                    URL,
                    "../map.txt",
                    Some(root.path().to_owned()),
                    &AtomicBool::new(false),
                )
                .unwrap();
            });
        }
    });
    assert_eq!(fs::read(target)?, b"keep");
    assert_eq!(fs::read_dir(root.path())?.count(), 8);
    Ok(())
}
#[test]
fn quarantine_never_hands_a_path_or_a_non_web_url_to_the_os() -> Result<()> {
    for (url, name) in [
        (URL, "../update.zip"),
        (URL, "file.zip:stream"),
        (URL, ".hidden"),
        ("file:///share", "update.zip"),
    ] {
        let staged = tempfile::NamedTempFile::new()?;
        let path = staged.path().to_owned();
        assert!(matches!(
            quarantine(staged, url, name),
            Err(SaveError::Changed)
        ));
        assert!(!path.exists());
    }
    Ok(())
}
