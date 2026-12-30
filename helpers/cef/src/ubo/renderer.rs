//! Check both the native document observer and the exact process it reported.
//! The observer catches a same-process reload, while the process handle catches
//! a crash even before the UI thread has handled the termination event.
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    process::{Pid, PidfdFlags, pidfd_open},
};

pub(super) struct Renderer {
    id: i32,
    process: OwnedFd,
}

impl Renderer {
    pub fn open(id: i32) -> Option<Self> {
        if id <= 0 {
            return None;
        }
        let process = pidfd_open(Pid::from_raw(id)?, PidfdFlags::empty()).ok()?;
        Some(Self { id, process })
    }

    pub fn live(&self, reported: i32) -> bool {
        if self.id != reported {
            return false;
        }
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
