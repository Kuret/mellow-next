//! Local consent is tied to one view in one running engine. Completion
//! exposes a read handle to a regular file, never a renderer-supplied path.
use anyhow::{Context, Result, bail, ensure};
use mellow_surface::{
    DownloadCommand as Command, DownloadEvent as Event, DownloadId, ViewId, stage_name,
};
use std::{
    fs::{self, File},
    path::Path,
};

#[derive(Default)]
pub(super) struct Transfer {
    last: Option<DownloadId>,
    active: Option<(DownloadId, Stage)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Offered,
    Accepted(u64),
    Ready(u64),
}

impl Transfer {
    pub fn record(&mut self, message: &Event) -> bool {
        match *message {
            Event::Offer(ref offer)
                if self.active.is_none() && self.last.is_none_or(|last| last < offer.id) =>
            {
                self.last = Some(offer.id);
                self.active = Some((offer.id, Stage::Offered));
            }
            Event::Progress { id, received } | Event::Complete { id, received } => {
                let Some((current, Stage::Accepted(previous))) = self.active else {
                    return false;
                };
                if id != current || received < previous {
                    return false;
                }
                let stage = if matches!(message, Event::Complete { .. }) {
                    Stage::Ready(received)
                } else {
                    Stage::Accepted(received)
                };
                self.active = Some((id, stage));
            }
            Event::Failed { id, .. } if self.active.is_some_and(|(current, _)| id == current) => {
                self.active = None;
            }
            _ => return false,
        }
        true
    }

    pub fn command(&mut self, command: &Command) -> bool {
        let Some((current, stage)) = self.active else {
            return false;
        };
        match *command {
            Command::Accept(id) if id == current && stage == Stage::Offered => {
                self.active = Some((id, Stage::Accepted(0)));
            }
            Command::Cancel(id) if id == current => self.active = None,
            _ => return false,
        }
        true
    }

    pub fn take(&mut self, id: DownloadId) -> Result<u64> {
        if let Some((current, Stage::Ready(length))) = self.active
            && current == id
        {
            self.active = None;
            return Ok(length);
        }
        bail!("This download is no longer available.")
    }
}

pub(super) fn take_file(root: &Path, view: ViewId, id: DownloadId, length: u64) -> Result<File> {
    let name = stage_name(view, id);
    let path = root.join(&name);
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open, openat};
        use std::os::unix::fs::MetadataExt;
        let flags = OFlags::CLOEXEC | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let dir = open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
        let file = File::from(openat(dir, name.as_str(), flags, Mode::empty())?);
        ensure!(
            file.metadata()?.nlink() == 1,
            "The downloaded file has an extra hard link."
        );
        file
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, GetFileInformationByHandle,
        };
        ensure!(
            root.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Invalid download folder."
        );
        let file = File::options()
            .read(true)
            // Exclude other readers and writers for the entire copy,
            // including while a Windows deletion is still pending.
            .share_mode(FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        ensure!(
            file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Invalid download file."
        );
        let mut metadata = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the live file owns the borrowed HANDLE, and metadata
        // is a writable record for the duration of this synchronous call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut metadata) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(
            metadata.nNumberOfLinks == 1,
            "The downloaded file has an extra hard link."
        );
        file
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() == length,
        "The downloaded file changed."
    );
    // The open handle remains valid if the browser or tab closes while
    // the UI is saving it. Nothing can claim the same staging file twice.
    fs::remove_file(path).context("Could not release the temporary download.")?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::{DownloadFailure, DownloadOffer};
    use std::io::Read;

    #[test]
    fn only_a_matching_confirmed_offer_can_release_bytes() {
        let id = DownloadId::MIN;
        let other = DownloadId::MAX;
        let offer = Event::Offer(DownloadOffer {
            id,
            url: "https://water.example".into(),
            name: "write.txt".into(),
            bytes: None,
        });
        let ready = Event::Complete { id, received: 32 };
        let mut transfer = Transfer::default();
        assert!(!transfer.command(&Command::Accept(id)));
        assert!(transfer.record(&offer));
        assert!(!transfer.record(&offer));
        assert!(!transfer.record(&ready));
        assert!(transfer.take(id).is_err());
        assert!(!transfer.command(&Command::Accept(other)));
        assert!(transfer.command(&Command::Accept(id)));
        assert!(!transfer.command(&Command::Accept(id)));
        assert!(!transfer.record(&Event::Complete {
            id: other,
            received: 0
        }));
        assert!(!transfer.record(&Event::Failed {
            id: other,
            reason: DownloadFailure::Expired
        }));
        assert!(transfer.record(&Event::Progress { id, received: 16 }));
        assert!(!transfer.record(&Event::Progress { id, received: 15 }));
        assert!(transfer.record(&ready));
        assert!(!transfer.record(&ready));
        assert!(transfer.take(other).is_err());
        assert_eq!(transfer.take(id).unwrap(), 32);
        assert!(transfer.take(id).is_err());
        assert!(!transfer.record(&offer));
        let mut canceled = Transfer::default();
        assert!(canceled.record(&offer));
        assert!(canceled.command(&Command::Cancel(id)));
        assert!(!canceled.record(&ready));
        assert!(!canceled.command(&Command::Accept(id)));
    }

    #[test]
    fn file_claim_checks_length_before_unlinking_the_private_copy() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let name = directory.path().join("1-2.pending");
        fs::write(&name, "hello")?;
        let take = |length| {
            take_file(
                directory.path(),
                ViewId::MIN,
                DownloadId::new(2).unwrap(),
                length,
            )
        };
        assert!(take(4).is_err());
        let mut file = take(5)?;
        // Windows may keep the name until the last handle closes. It
        // must already refuse a second claim on the staged contents.
        assert!(take(5).is_err());
        #[cfg(unix)]
        {
            assert!(!name.exists());
            directory.close()?;
        }
        let mut bytes = String::new();
        file.read_to_string(&mut bytes)?;
        assert_eq!(bytes, "hello");
        drop(file);
        assert!(!name.exists());
        #[cfg(windows)]
        directory.close()?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_staging_link_cannot_read_or_remove_another_file() -> Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let name = dir.path().join("1-1.pending");
        let target = dir.path().join("source");
        fs::write(&target, "hello")?;
        symlink(&target, &name)?;
        let take = || take_file(dir.path(), ViewId::MIN, DownloadId::MIN, 5);
        assert!(take().is_err());
        fs::remove_file(&name)?;
        fs::hard_link(&target, &name)?;
        assert!(take().is_err());
        assert_eq!(fs::read_to_string(target)?, "hello");
        Ok(())
    }
}
