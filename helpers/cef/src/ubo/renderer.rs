//! Check both the native document observer and the exact process it reported.
//! The observer catches a same-process reload, while the process handle catches
//! a crash even before the UI thread has handled the termination event.
#[cfg(target_os = "linux")]
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    process::{Pid, PidfdFlags, pidfd_open},
};

#[cfg(target_os = "macos")]
use rustix::{
    event::{
        Timespec,
        kqueue::{Event, EventFilter, EventFlags, ProcessEvents, kevent_timespec, kqueue},
    },
    fd::OwnedFd,
    process::Pid,
};
#[cfg(target_os = "macos")]
use std::sync::Mutex;

#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

pub(super) struct Renderer {
    id: i32,
    #[cfg(target_os = "linux")]
    process: OwnedFd,
    #[cfg(windows)]
    process: OwnedHandle,
    /// The kernel reports an exit once. Forget the queue when it does.
    #[cfg(target_os = "macos")]
    process: Mutex<Option<OwnedFd>>,
}

impl Renderer {
    pub fn open(id: i32) -> Option<Self> {
        if id <= 0 {
            return None;
        }
        #[cfg(target_os = "linux")]
        let process = pidfd_open(Pid::from_raw(id)?, PidfdFlags::empty()).ok()?;
        #[cfg(target_os = "macos")]
        let process = {
            let queue = kqueue().ok()?;
            let exit = Event::new(
                EventFilter::Proc {
                    pid: Pid::from_raw(id)?,
                    flags: ProcessEvents::EXIT,
                },
                EventFlags::ADD,
                std::ptr::null_mut(),
            );
            // Registering fails if the process is already gone.
            // SAFETY: the filter names a process, not a file descriptor.
            unsafe { kevent_timespec(&queue, &[exit], &mut [] as &mut [Event], None) }.ok()?;
            Mutex::new(Some(queue))
        };
        #[cfg(windows)]
        let process = {
            // SAFETY: a positive id comes from the CEF observer. Only wait
            // access is requested. The handle is private to this process.
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, id as u32) };
            if handle.is_null() {
                return None;
            }
            // SAFETY: OpenProcess returned a new, non-null, owned handle.
            unsafe { OwnedHandle::from_raw_handle(handle) }
        };
        Some(Self { id, process })
    }

    pub fn live(&self, reported: i32) -> bool {
        if self.id != reported {
            return false;
        }
        self.running()
    }

    #[cfg(windows)]
    fn running(&self) -> bool {
        // SAFETY: the handle is live for this call. Zero never blocks.
        // Signalled (exited) or a failed wait both suspend requests.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    // The UI and IO threads both ask. Only one of them may take the event.
    #[cfg(target_os = "macos")]
    fn running(&self) -> bool {
        let mut process = self.process.lock().unwrap();
        let Some(queue) = process.as_ref() else {
            return false;
        };
        let mut events = Vec::with_capacity(1);
        loop {
            // SAFETY: no changes, so there is no descriptor to outlive.
            let result = unsafe {
                kevent_timespec(
                    queue,
                    &[],
                    rustix::buffer::spare_capacity(&mut events),
                    Some(&Timespec::default()),
                )
            };
            match result {
                Ok(0) => return true,
                Err(rustix::io::Errno::INTR) => continue,
                _ => break,
            }
        }
        *process = None;
        false
    }

    #[cfg(target_os = "linux")]
    fn running(&self) -> bool {
        let mut fds = [PollFd::new(&self.process, PollFlags::IN)];
        loop {
            match poll(&mut fds, Some(&Timespec::default())) {
                Ok(0) => return true,
                Err(rustix::io::Errno::INTR) => continue,
                _ => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn only_the_original_live_process_is_accepted() -> std::io::Result<()> {
        const CHILD: &str = "MELLOW_TEST_BACKGROUND_PROCESS";
        if std::env::var_os(CHILD).is_some() {
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())?;
            return Ok(());
        }
        assert!(Renderer::open(0).is_none());
        assert!(Renderer::open(-1).is_none());
        let mut child = Command::new(std::env::current_exe()?)
            .arg("only_the_original_live_process_is_accepted")
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let id = i32::try_from(child.id()).unwrap();
        let process = Renderer::open(id).unwrap();
        assert!(process.live(id));
        assert!(!process.live(0));
        assert!(!process.live(std::process::id() as i32));
        assert!(child.wait()?.success());
        assert!(!process.live(id));
        Ok(())
    }
}
