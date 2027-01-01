//! Own the helper and all its renderer processes for one tab. Always try a
//! normal browser shutdown first. A blocked or crashed broker cannot complete
//! its own shutdown, so the supervisor must also retire any remaining children.
use std::{
    io,
    process::{Child, Command, ExitStatus},
};

#[cfg(unix)]
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
#[cfg(windows)]
use std::os::windows::io::OwnedHandle;

pub(super) struct Process {
    pub(super) child: Child,
    #[cfg(unix)]
    group: Option<Pid>,
    #[cfg(windows)]
    _job: OwnedHandle,
}

impl Process {
    #[cfg(unix)]
    pub(super) fn spawn(command: &mut Command) -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        #[cfg(target_os = "linux")]
        {
            // The thread launching this helper is its supervisor until exit.
            // If Mellow dies mid-write or the helper cannot read EOF, stop
            // the broker before another session reclaims its profile.
            let parent = rustix::process::getpid();
            // SAFETY: Only Linux prctl/getppid syscalls and by-value errno
            // conversions are used between fork and exec. No allocation,
            // logging, environment lookups or locks.
            unsafe {
                command.pre_exec(move || {
                    rustix::process::set_parent_process_death_signal(Some(Signal::KILL))?;
                    // A parent already gone when prctl ran sends no signal.
                    if rustix::process::getppid() != Some(parent) {
                        return Err(io::Error::from_raw_os_error(
                            rustix::io::Errno::SRCH.raw_os_error(),
                        ));
                    }
                    Ok(())
                });
            }
        }
        let child = command.process_group(0).spawn()?;
        Ok(Self {
            group: Some(Pid::from_child(&child)),
            child,
        })
    }

    #[cfg(windows)]
    pub(super) fn spawn(command: &mut Command) -> io::Result<Self> {
        Self::spawn_windows(command, 0)
    }

    #[cfg(windows)]
    fn spawn_windows(command: &mut Command, flags: u32) -> io::Result<Self> {
        use std::os::windows::{
            io::{AsRawHandle, FromRawHandle},
            process::{ChildExt, CommandExt},
        };
        use windows_sys::Win32::System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            Threading::{CREATE_SUSPENDED, ResumeThread},
        };

        // This unnamed job has no UI or breakaway exceptions. Windows can
        // nest the engine's own sandbox jobs beneath it. The job handle is
        // held only in the shell, so a shell crash also closes it.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW transferred a new non-null handle to us.
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: info is the complete structure for this information class.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // Attach before the first instruction, including the CEF bootstrap
        // or Firefox launcher. Drop also cleans up a failed assignment.
        let process = Self {
            child: command.creation_flags(CREATE_SUSPENDED | flags).spawn()?,
            _job: job,
        };
        // SAFETY: all borrowed handles stay live through both calls.
        if unsafe {
            AssignProcessToJobObject(process._job.as_raw_handle(), process.child.as_raw_handle())
                == 0
                || ResumeThread(process.child.main_thread_handle().as_raw_handle()) == u32::MAX
        } {
            return Err(io::Error::last_os_error());
        }
        Ok(process)
    }

    /// Firefox can keep the launcher alive while a second process owns
    /// the chrome window. Pin the process object before testing membership.
    /// No handle from an unrelated job can become a source of textures.
    #[cfg(windows)]
    pub(super) fn texture_source(&self, pid: u32) -> Option<OwnedHandle> {
        self.job_member(
            pid,
            windows_sys::Win32::System::Threading::PROCESS_DUP_HANDLE,
        )
    }

    #[cfg(windows)]
    pub(super) fn renderer_member(&self, pid: u32) -> Option<OwnedHandle> {
        if pid == self.child.id() {
            return None;
        }
        self.job_member(pid, 0)
    }

    #[cfg(windows)]
    fn job_member(&self, pid: u32, extra: u32) -> Option<OwnedHandle> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::Win32::System::{
            JobObjects::IsProcessInJob,
            Threading::{OpenProcess, PROCESS_QUERY_INFORMATION},
        };

        if pid == 0 || pid == std::process::id() {
            return None;
        }
        // SAFETY: use a non-inheritable process handle. Wine also
        // requires the full query right for the job membership check.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | extra, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: OpenProcess transferred a fresh handle to the caller.
        let source = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut member = 0;
        // SAFETY: both owned handles outlive the query and the output
        // is the BOOL expected by IsProcessInJob.
        let ok = unsafe {
            IsProcessInJob(
                source.as_raw_handle(),
                self._job.as_raw_handle(),
                &mut member,
            )
        };
        (ok != 0 && member != 0).then_some(source)
    }

    #[cfg(unix)]
    fn close_group(&mut self) {
        if let Some(pid) = self.group.take() {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        #[cfg(unix)]
        if let Some(pid) = self.group {
            // Leave the leader waitable until the group has been signalled.
            // Reaping it first could allow the numeric ID to be recycled.
            let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            match waitid(WaitId::Pid(pid), flags) {
                Ok(None) | Err(rustix::io::Errno::INTR) => return Ok(None),
                Ok(Some(_)) => self.close_group(),
                Err(error) => {
                    if error == rustix::io::Errno::CHILD {
                        self.group = None;
                    }
                    return Err(error.into());
                }
            }
        }
        self.child.try_wait()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.close_group();
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Owned by the account supervisor, independent of the blocking SDK worker.
/// On Linux the launching thread must live for the lifetime of the account.
pub struct PasswordProcess(Option<Process>);

impl PasswordProcess {
    pub fn start(
        binary: &std::path::Path,
    ) -> anyhow::Result<(Self, std::process::ChildStdout, std::process::ChildStdin)> {
        Self::start_with(binary, &[])
    }

    /// Same as `start`, with arguments fixed by the caller. They are passed
    /// as they are, never through a shell.
    pub fn start_with(
        binary: &std::path::Path,
        args: &[&str],
    ) -> anyhow::Result<(Self, std::process::ChildStdout, std::process::ChildStdin)> {
        use std::process::Stdio;
        anyhow::ensure!(binary.is_absolute(), "Invalid helper path.");
        let mut command = Command::new(binary);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear();
        #[cfg(target_os = "linux")]
        let keys = ["HOME", "XDG_RUNTIME_DIR"];
        #[cfg(all(unix, not(target_os = "linux")))]
        let keys = ["HOME", "TMPDIR"];
        #[cfg(windows)]
        let keys = [
            "SystemRoot",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
        ];
        for key in keys {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        #[cfg(unix)]
        let mut process = {
            use rustix::process::{Resource, Rlimit, setrlimit};
            use std::os::unix::process::CommandExt;
            // SAFETY: Only setrlimit and errno conversion before exec.
            unsafe {
                command.pre_exec(|| {
                    setrlimit(
                        Resource::Core,
                        Rlimit {
                            current: Some(0),
                            maximum: Some(0),
                        },
                    )?;
                    Ok(())
                });
            }
            Process::spawn(&mut command)?
        };
        #[cfg(windows)]
        let mut process = Process::spawn_windows(
            &mut command,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        )?;
        let reader = process.child.stdout.take().unwrap();
        let writer = process.child.stdin.take().unwrap();
        Ok((Self(Some(process)), reader, writer))
    }

    pub fn terminate(&mut self) {
        self.0.take();
    }

    /// Whether the program ended well, or `None` while it still runs.
    pub fn succeeded(&mut self) -> io::Result<Option<bool>> {
        match &mut self.0 {
            Some(process) => Ok(process.try_wait()?.map(|status| status.success())),
            None => Ok(Some(false)),
        }
    }
}

/// Resolves a program at a fixed location. On Unix, nobody but an
/// administrator may be able to replace the file. On a Mac its owner may also
/// be the user, because Homebrew installs programs that way.
pub fn trusted_program(path: &std::path::Path) -> Option<std::path::PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let path = path.canonicalize().ok()?;
    let file = path.metadata().ok()?;
    if !file.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = file.uid();
        let owned = owner == 0
            || (cfg!(target_os = "macos") && owner == rustix::process::geteuid().as_raw());
        if !owned || file.mode() & 0o022 != 0 || file.mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        process::Stdio,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[cfg(unix)]
    #[test]
    fn private_account_process_terminates_while_its_writer_is_still_open() -> anyhow::Result<()> {
        use std::path::Path;
        assert!(PasswordProcess::start(Path::new("cat")).is_err());
        let (mut helper, reader, mut writer) = PasswordProcess::start(Path::new("/bin/cat"))?;
        let mut reader = BufReader::new(reader);
        writeln!(writer, "hello")?;
        let mut line = String::new();
        reader.read_line(&mut line)?;
        assert_eq!(line, "hello\n");
        helper.terminate();
        helper.terminate();
        assert_eq!(reader.read_line(&mut line)?, 0);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn fixed_arguments_reach_the_program_and_its_result_is_reported() -> anyhow::Result<()> {
        use std::{io::Read, path::Path};
        for (script, success) in [("printf '%s' \"$1\"", true), ("exit 3", false)] {
            let (mut process, mut reader, _) =
                PasswordProcess::start_with(Path::new("/bin/sh"), &["-c", script, "sh", "a b;c"])?;
            let mut text = String::new();
            reader.read_to_string(&mut text)?;
            assert_eq!(text, if success { "a b;c" } else { "" });
            let until = Instant::now() + Duration::from_secs(5);
            let result = loop {
                if let Some(result) = process.succeeded()? {
                    break result;
                }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(result, success);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_an_administrators_program_is_trusted() -> io::Result<()> {
        use std::{os::unix::fs::PermissionsExt, path::Path};
        assert!(trusted_program(Path::new("/bin/sh")).is_some());
        assert!(trusted_program(Path::new("sh")).is_none());
        assert!(trusted_program(Path::new("/bin")).is_none());
        assert!(trusted_program(Path::new("/nonexistent/op")).is_none());
        let dir = tempfile::tempdir()?;
        let own = dir.path().join("op");
        std::fs::write(&own, "")?;
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o777))?;
        assert!(trusted_program(&own).is_none());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn texture_source_is_bound_to_one_helper_tree() -> io::Result<()> {
        const LEAF: &str = "MELLOW_TEXTURE_TEST";
        if std::env::var_os(LEAF).is_some() {
            thread::sleep(Duration::from_secs(8));
            return Ok(());
        }
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.env(LEAF, "1")
            .args([
                "--exact",
                "pipe::process::tests::texture_source_is_bound_to_one_helper_tree",
            ])
            .stdout(Stdio::null());
        let first = Process::spawn(&mut cmd)?;
        let second = Process::spawn(&mut cmd)?;
        assert!(first.texture_source(first.child.id()).is_some());
        assert!(first.texture_source(second.child.id()).is_none());
        assert!(first.texture_source(std::process::id()).is_none());
        assert!(first.texture_source(0).is_none());
        assert!(first.renderer_member(first.child.id()).is_none());
        assert!(first.renderer_member(second.child.id()).is_none());
        assert!(first.renderer_member(std::process::id()).is_none());
        assert!(first.renderer_member(0).is_none());
        Ok(())
    }

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn crashing_browser_retires_a_helper_that_ignores_eof() -> io::Result<()> {
        const MODE: &str = "MELLOW_PROCESS_EXIT_TEST";
        fn command(mode: &str) -> io::Result<Command> {
            let mut cmd = Command::new(std::env::current_exe()?);
            cmd.args([
                "--nocapture",
                "--exact",
                "pipe::process::tests::crashing_browser_retires_a_helper_that_ignores_eof",
            ])
            .env(MODE, mode);
            Ok(cmd)
        }
        let limit = Duration::from_secs(5);
        match std::env::var(MODE).as_deref() {
            Ok("helper") => {
                println!("ready");
                io::stdout().flush()?;
                thread::sleep(limit * 3);
            }
            Ok("browser") => {
                let mut helper = Process::spawn(&mut command("helper")?)?;
                helper.child.wait()?;
            }
            _ => {
                let mut browser = command("browser")?.stdout(Stdio::piped()).spawn()?;
                let pipe = browser.stdout.take().unwrap();
                let (send, receive) = mpsc::channel();
                let reader = thread::spawn(move || {
                    for line in BufReader::new(pipe).lines() {
                        if line.unwrap().trim_end().ends_with("ready") {
                            send.send(()).unwrap();
                        }
                    }
                });
                receive.recv_timeout(limit).unwrap();
                browser.kill()?;
                browser.wait()?;
                assert_eq!(
                    receive.recv_timeout(limit),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                );
                reader.join().unwrap();
            }
        }
        Ok(())
    }

    #[test]
    fn terminate_the_full_tree_even_after_the_leader_exits() {
        const MODE: &str = "MELLOW_PROCESS_TREE_TEST";
        fn command(mode: &str) -> Command {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--nocapture",
                "--exact",
                "pipe::process::tests::terminate_the_full_tree_even_after_the_leader_exits",
            ])
            .env(MODE, mode);
            cmd
        }
        let limit = Duration::from_secs(8);
        if let Ok(mode) = std::env::var(MODE) {
            if mode == "leaf" {
                println!("leaf {}", std::process::id());
                io::stdout().flush().unwrap();
                thread::sleep(limit * 3);
            } else {
                // The exit case simulates a broker crash after spawning its
                // renderer. The supervisor above owns cleanup in both cases.
                #[expect(clippy::zombie_processes, reason = "exercise an orphaned renderer")]
                let mut leaf = command("leaf").spawn().unwrap();
                if mode == "wait" {
                    leaf.wait().unwrap();
                }
            }
            return;
        }
        for mode in ["wait", "exit"] {
            let mut process = Process::spawn(command(mode).stdout(Stdio::piped())).unwrap();
            let pipe = process.child.stdout.take().unwrap();
            let (send, receive) = mpsc::channel();
            let reader = thread::spawn(move || {
                for line in BufReader::new(pipe).lines() {
                    if let Some((_, id)) = line.unwrap().trim_end().rsplit_once("leaf ") {
                        send.send(id.parse::<u32>().unwrap()).unwrap();
                    }
                }
            });
            let broker = receive.recv_timeout(limit).unwrap();
            assert_ne!(broker, process.child.id());
            #[cfg(windows)]
            assert!(process.texture_source(broker).is_some());
            if mode == "exit" {
                // A grandchild keeps the pipe open after its parent exits.
                // Wait for that parent to finish before polling its status.
                let start = Instant::now();
                while process.try_wait().unwrap().is_none() {
                    assert!(start.elapsed() < limit);
                    thread::sleep(Duration::from_millis(10));
                }
            } else {
                assert!(process.try_wait().unwrap().is_none());
            }
            drop(process);
            assert_eq!(
                receive.recv_timeout(limit),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            reader.join().unwrap();
        }
    }
}
