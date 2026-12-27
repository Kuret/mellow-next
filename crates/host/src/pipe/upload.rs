//! Local file choices never go through a navigation, the profile database
//! or the renderer's message parser. The native picker supplies read-only
//! handles. Only an explicit second action makes temporary copies.
use super::{PipeHost, State};
use anyhow::{Context, Result, ensure};
use mellow_surface::{
    Control, MAX_UPLOAD_FILES, UPLOAD_LIMIT, UploadEvent, UploadId, UploadReply, UploadRequest,
    ViewId, upload_folder, upload_name,
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Weak, atomic::Ordering},
    time::SystemTime,
};
use tempfile::TempDir;

const GONE: &str = "The page is no longer waiting for a file.";
const FILE: &str = "Choose a regular file with a visible name.";
const LIMIT: &str = "Choose up to 16 files. Each tab can share up to 256 MiB in total.";
const CHANGED: &str = "A file changed after you chose it. Choose the files again.";

#[derive(Default)]
pub(super) struct Inbox {
    last: Option<UploadId>,
    active: bool,
    waiting: Option<UploadRequest>,
    // A File can be read long after the HTML change event. Keep copies
    // until the tab closes, subject to a per-view bound.
    retained: Vec<PreparedUpload>,
}

impl Inbox {
    pub fn record(&mut self, event: &UploadEvent) -> bool {
        match event {
            UploadEvent::Show(request)
                if !self.active && self.last.is_none_or(|last| last < request.id) =>
            {
                self.last = Some(request.id);
                self.active = true;
                self.waiting = Some(request.clone());
            }
            UploadEvent::Closed { id, selected } if self.active && Some(*id) == self.last => {
                self.active = false;
                self.waiting = None;
                if !selected && self.retained.last().is_some_and(|files| files.id == *id) {
                    self.retained.pop();
                }
            }
            _ => return false,
        }
        true
    }

    fn budget(&self, id: UploadId) -> Option<(usize, u64)> {
        let request = self.waiting.as_ref().filter(|r| r.id == id)?;
        let bytes: u64 = self.retained.iter().map(|files| files.bytes).sum();
        let used: usize = self.retained.iter().map(|files| files.names.len()).sum();
        let count = if request.multiple {
            MAX_UPLOAD_FILES
        } else {
            1
        };
        Some((
            count.min(64usize.saturating_sub(used)),
            UPLOAD_LIMIT.saturating_sub(bytes),
        ))
    }

    fn accept(
        &mut self,
        owner: &Arc<State>,
        id: UploadId,
        selection: Option<PreparedUpload>,
    ) -> Option<UploadReply> {
        let (count, bytes) = self.budget(id)?;
        let mut reply = UploadReply::cancel(id);
        if let Some(files) = selection {
            if files.id != id
                || !files.owner.ptr_eq(&Arc::downgrade(owner))
                || files.names.is_empty()
                || files.names.len() > count
                || files.bytes > bytes
            {
                return None;
            }
            reply.names.clone_from(&files.names);
            self.retained.push(files);
        }
        self.waiting = None;
        Some(reply)
    }
}

impl PipeHost {
    pub(super) fn pick_target(&self, id: UploadId) -> Option<UploadTarget> {
        let view = self.view?;
        let root = self.profile.as_ref()?.upgrade()?.staging.get()?.clone();
        let target = UploadTarget {
            owner: Arc::downgrade(&self.state),
            view,
            id,
            root,
        };
        target.budget()?;
        Some(target)
    }

    pub(super) fn send_files(&self, id: UploadId, selection: Option<PreparedUpload>) -> bool {
        if self.view.is_none()
            || self.state.stop.load(Ordering::Acquire)
            || selection.is_some() && self.state.frozen.load(Ordering::Acquire)
        {
            return false;
        }
        let answer = self
            .state
            .upload
            .lock()
            .unwrap()
            .accept(&self.state, id, selection);
        let Some(reply) = answer else {
            return false;
        };
        self.post(Control::Upload(reply));
        !self.state.stop.load(Ordering::Acquire)
    }
}

pub struct UploadTarget {
    owner: Weak<State>,
    view: ViewId,
    id: UploadId,
    root: PathBuf,
}

impl UploadTarget {
    fn budget(&self) -> Option<(usize, u64)> {
        let owner = self.owner.upgrade()?;
        if owner.stop.load(Ordering::Acquire) || owner.frozen.load(Ordering::Acquire) {
            return None;
        }
        owner.upload.lock().unwrap().budget(self.id)
    }

    /// Call on a worker. Open the selection once. Future changes to the
    /// path cannot silently replace the chosen file.
    pub fn choose(self, paths: Vec<PathBuf>) -> Result<FileSelection> {
        let (count, limit) = self.budget().context(GONE)?;
        ensure!(!paths.is_empty() && paths.len() <= count, LIMIT);
        let mut bytes = 0;
        let mut files = Vec::new();
        for path in paths {
            let item = Picked::open(&path).context(FILE)?;
            ensure!(item.bytes <= limit - bytes, LIMIT);
            bytes += item.bytes;
            files.push(item);
        }
        self.budget().context(GONE)?;
        Ok(FileSelection {
            target: self,
            files,
            bytes,
        })
    }
}

struct Picked {
    name: String,
    file: File,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl Picked {
    fn open(path: &Path) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| upload_name(n))
            .context(FILE)?
            .to_owned();
        ensure!(
            path.is_absolute() && path.symlink_metadata()?.is_file(),
            FILE
        );
        #[cfg(unix)]
        let file = {
            use rustix::fs::{Mode, OFlags, open};
            let flags = OFlags::CLOEXEC | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
            File::from(open(path, flags, Mode::empty())?)
        };
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            };
            let file = File::options()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            ensure!(
                file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                FILE
            );
            file
        };
        let details = file.metadata()?;
        ensure!(details.is_file(), FILE);
        Ok(Self {
            name,
            file,
            bytes: details.len(),
            modified: details.modified().ok(),
        })
    }

    fn unchanged(&self) -> Result<bool> {
        let details = self.file.metadata()?;
        Ok(details.len() == self.bytes && details.modified().ok() == self.modified)
    }
}

pub struct FileSelection {
    target: UploadTarget,
    files: Vec<Picked>,
    bytes: u64,
}

impl FileSelection {
    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&str, u64)> {
        self.files
            .iter()
            .map(|item| (item.name.as_str(), item.bytes))
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Run off the UI thread after the user checks the names and confirms.
    /// Drop the result on cancellation to remove every partial copy.
    pub fn prepare(self) -> Result<PreparedUpload> {
        let UploadTarget { view, id, .. } = self.target;
        let (count, limit) = self.target.budget().context(GONE)?;
        ensure!(self.bytes <= limit && self.files.len() <= count, LIMIT);
        ensure!(self.target.root.symlink_metadata()?.is_dir(), GONE);
        let directory = tempfile::Builder::new()
            .prefix(&upload_folder(view, id))
            .rand_bytes(0)
            .tempdir_in(&self.target.root)?;
        let mut names = Vec::new();
        let mut buffer = vec![0; 128 * 1024];
        for (index, mut picked) in self.files.into_iter().enumerate() {
            ensure!(picked.unchanged()?, CHANGED);
            let folder = directory.path().join(index.to_string());
            fs::create_dir(&folder)?;
            let mut out = File::create_new(folder.join(&picked.name))?;
            let mut remaining = picked.bytes;
            loop {
                self.target.budget().context(GONE)?;
                let len = picked.file.read(&mut buffer)?;
                if len == 0 {
                    break;
                }
                remaining = remaining.checked_sub(len as u64).context(CHANGED)?;
                out.write_all(&buffer[..len])?;
            }
            ensure!(remaining == 0 && picked.unchanged()?, CHANGED);
            out.flush()?;
            names.push(picked.name);
        }
        Ok(PreparedUpload {
            owner: self.target.owner,
            id,
            names,
            bytes: self.bytes,
            _directory: directory,
        })
    }
}

/// The private directory moves into the owning view only after a final
/// identity check. A late reply cannot reach a new renderer generation.
pub struct PreparedUpload {
    owner: Weak<State>,
    id: UploadId,
    names: Vec<String>,
    bytes: u64,
    _directory: TempDir,
}
#[cfg(test)]
mod tests {
    use super::*;
    fn show(state: &Arc<State>, id: UploadId, multiple: bool) -> bool {
        state
            .upload
            .lock()
            .unwrap()
            .record(&UploadEvent::Show(UploadRequest {
                id,
                origin: "https://lake.example".into(),
                multiple,
            }))
    }
    fn target(owner: &Arc<State>, root: &TempDir) -> UploadTarget {
        UploadTarget {
            owner: Arc::downgrade(owner),
            view: ViewId::MIN,
            id: UploadId::MIN,
            root: root.path().to_owned(),
        }
    }
    fn close(owner: &Arc<State>, selected: bool) -> bool {
        owner.upload.lock().unwrap().record(&UploadEvent::Closed {
            id: UploadId::MIN,
            selected,
        })
    }
    #[test]
    fn only_a_second_action_exposes_a_private_copy_to_one_tab() -> Result<()> {
        let here = Arc::new(State::default());
        let elsewhere = Arc::new(State::default());
        let id = UploadId::MIN;
        let root = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let first = source.path().join("Water.txt");
        fs::write(&first, b"chosen")?;
        assert!(target(&here, &root).choose(vec![first.clone()]).is_err());
        assert!(show(&here, id, true));
        assert!(show(&elsewhere, id, true));
        let chosen = target(&here, &root).choose(vec![first.clone()])?;
        assert_eq!(chosen.entries().collect::<Vec<_>>(), [("Water.txt", 6)]);
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        // Replacing a path after review cannot substitute new bytes.
        fs::rename(&first, source.path().join("renamed"))?;
        fs::write(&first, b"second")?;
        let staged = chosen.prepare()?;
        let private = root.path().join("1-1.upload/0/Water.txt");
        assert_eq!(fs::read(&private)?, b"chosen");
        assert!(
            elsewhere
                .upload
                .lock()
                .unwrap()
                .accept(&elsewhere, id, Some(staged))
                .is_none()
        );
        assert!(!private.exists());
        let picked = target(&here, &root).choose(vec![first.clone(), first.clone()])?;
        assert_eq!(picked.bytes(), 12);
        let staged = picked.prepare()?;
        let result = here
            .upload
            .lock()
            .unwrap()
            .accept(&here, id, Some(staged))
            .unwrap();
        assert_eq!(result.names, ["Water.txt", "Water.txt"]);
        assert!(
            here.upload
                .lock()
                .unwrap()
                .accept(&here, id, None)
                .is_none()
        );
        assert!(close(&here, true));
        assert!(!close(&here, false));
        assert!(!show(&here, id, true));
        assert_eq!(fs::read(private)?, b"second");
        drop(here);
        assert!(root.path().read_dir()?.next().is_none());
        assert_eq!(fs::read(first)?, b"second");
        Ok(())
    }

    #[test]
    fn changes_repeated_answers_and_navigation_remove_partial_copies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let a = source.path().join("draft.txt");
        let b = source.path().join("notes.md");
        fs::write(&a, b"good")?;
        fs::write(&b, b"first")?;
        let owner = Arc::new(State::default());
        assert!(show(&owner, UploadId::MIN, true));
        let pending = target(&owner, &root).choose(vec![a.clone(), b.clone()])?;
        fs::write(&b, b"changed")?;
        assert!(pending.prepare().is_err());
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        let hidden = target(&owner, &root).choose(vec![a.clone()])?;
        owner.frozen.store(true, Ordering::Release);
        assert!(hidden.prepare().is_err());
        owner.frozen.store(false, Ordering::Release);
        let on_screen = target(&owner, &root).choose(vec![a.clone()])?;
        let late = target(&owner, &root).choose(vec![a])?.prepare()?;
        assert!(close(&owner, false));
        assert!(on_screen.prepare().is_err());
        assert!(
            owner
                .upload
                .lock()
                .unwrap()
                .accept(&owner, UploadId::MIN, Some(late))
                .is_none()
        );
        assert!(root.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn limits_fail_before_staging() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let owner = Arc::new(State::default());
        assert!(show(&owner, UploadId::MIN, false));
        let choose = |paths| target(&owner, &root).choose(paths);
        let file = source.path().join("one.txt");
        fs::write(&file, b"")?;
        assert!(choose(vec![file.clone(), file.clone()]).is_err());
        assert!(choose(vec![]).is_err());
        assert!(choose(vec![source.path().into()]).is_err());
        assert!(choose(vec![PathBuf::from("relative")]).is_err());
        let hidden = source.path().join(".private");
        fs::write(&hidden, b"data")?;
        assert!(choose(vec![hidden]).is_err());
        #[cfg(unix)]
        {
            let link = source.path().join("link.txt");
            std::os::unix::fs::symlink(&file, &link)?;
            assert!(choose(vec![link]).is_err());
            let fifo = source.path().join("pipe");
            rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::RUSR)?;
            assert!(choose(vec![fifo]).is_err());
        }
        let large = source.path().join("large");
        File::create(&large)?.set_len(UPLOAD_LIMIT + 1)?;
        assert!(choose(vec![large]).is_err());
        assert!(root.path().read_dir()?.next().is_none());
        Ok(())
    }
}
