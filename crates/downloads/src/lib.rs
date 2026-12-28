//! Publish a confirmed download without exposing the chosen location to a
//! browser engine. Never launch, extract or overwrite files.
use mellow_address::{DOWNLOAD_LIMIT, download_name, parse_web};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use thiserror::Error;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[derive(Debug, Error)]
pub enum SaveError {
    #[error("Choose another download folder.")]
    Folder,
    #[error("The download changed before it could be saved.")]
    Changed,
    #[error("The system couldn’t verify the download.")]
    Attachment,
    #[error("Download cancelled.")]
    Cancelled,
    #[error("Couldn’t save the file. Check the folder permissions and free space.")]
    Write(#[from] io::Error),
}

type Result<T> = std::result::Result<T, SaveError>;

pub fn default_folder() -> Option<PathBuf> {
    dirs::download_dir()
        .filter(|dir| dir.is_absolute())
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
}

/// A user-selected folder must already exist. Only the standard Downloads
/// folder may be created, and only after the user picks that command.
pub fn save(
    mut source: File,
    bytes: u64,
    url: &str,
    name: &str,
    directory: Option<PathBuf>,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    check(cancel)?;
    let origin = web_origin(url)?;
    let meta = source.metadata()?;
    if !meta.is_file() || meta.len() != bytes || bytes > DOWNLOAD_LIMIT {
        return Err(SaveError::Changed);
    }
    let folder = if let Some(path) = directory {
        path
    } else {
        let path = default_folder().ok_or(SaveError::Folder)?;
        if !path.is_dir() && fs::create_dir(&path).is_err() && !path.is_dir() {
            return Err(SaveError::Folder);
        }
        path
    };
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(SaveError::Folder);
    }
    let name = download_name(name);
    // Give attachment services the real suffix for type-based policy. A
    // private directory on the destination volume keeps publication atomic.
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let staging = builder.prefix(".mellow-").tempdir_in(&folder)?;
    let ext = name.rsplit_once('.').ok_or(SaveError::Changed)?.1;
    let mut temporary = tempfile::Builder::new()
        .prefix("download-")
        .suffix(&format!(".{ext}"))
        .tempfile_in(staging.path())?;
    let mut buffer = vec![0; 128 * 1024];
    let mut copied = 0;
    loop {
        check(cancel)?;
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        if copied > bytes {
            return Err(SaveError::Changed);
        }
        temporary.write_all(&buffer[..count])?;
    }
    if copied != bytes {
        return Err(SaveError::Changed);
    }
    check(cancel)?;
    let path = finish(temporary, &origin, &name)?;
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() != bytes {
        return Err(SaveError::Changed);
    }
    publish(path, &folder, &name, cancel)
}

fn web_origin(url: &str) -> Result<String> {
    // Origin metadata must not contain a query, fragment or private path.
    Ok(parse_web(url)
        .ok_or(SaveError::Changed)?
        .origin()
        .ascii_serialization())
}

/// Apply the same system policy to a verified update as to a user download.
/// The caller still owns the temporary file and must recheck it before publication.
pub fn quarantine(
    staged: tempfile::NamedTempFile,
    url: &str,
    name: &str,
) -> Result<tempfile::TempPath> {
    if name.is_empty()
        || name.len() > 200
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        || name.starts_with('.')
    {
        return Err(SaveError::Changed);
    }
    finish(staged, &web_origin(url)?, name)
}

fn finish(
    temporary: tempfile::NamedTempFile,
    origin: &str,
    _name: &str,
) -> Result<tempfile::TempPath> {
    #[cfg(target_os = "linux")]
    linux_origin(temporary.as_file(), origin)?;
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let _ = origin;
    temporary.as_file().sync_all()?;
    let path = temporary.into_temp_path();
    #[cfg(target_os = "windows")]
    windows::attach(&path, origin, _name)?;
    #[cfg(target_os = "macos")]
    macos::quarantine(&path, origin)?;
    Ok(path)
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(SaveError::Cancelled)
    } else {
        Ok(())
    }
}

fn publish(
    mut path: tempfile::TempPath,
    folder: &Path,
    name: &str,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let (stem, ext) = name.rsplit_once('.').ok_or(SaveError::Changed)?;
    for index in 1..=999 {
        check(cancel)?;
        let file = if index == 1 {
            folder.join(name)
        } else {
            folder.join(format!("{stem} ({index}).{ext}"))
        };
        match path.persist_noclobber(&file) {
            Ok(()) => return Ok(file),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => path = error.path,
            Err(error) => return Err(error.error.into()),
        }
    }
    Err(SaveError::Folder)
}

#[cfg(target_os = "linux")]
fn linux_origin(file: &File, origin: &str) -> Result<()> {
    use rustix::{
        fs::{XattrFlags, fsetxattr},
        io::Errno,
    };
    match fsetxattr(
        file,
        "user.xdg.origin.url",
        origin.as_bytes(),
        XattrFlags::CREATE,
    ) {
        Ok(()) | Err(Errno::NOTSUP) => Ok(()),
        Err(error) => Err(io::Error::from(error).into()),
    }
}

#[cfg(test)]
mod tests;
