//! Some Windows display drivers terminate the caller while opening a
//! shared texture, before the API can return an HRESULT. Try the complete
//! round trip once in a disposable process before starting either engine.
use super::{Process, TemporaryHome, isolated};
use std::{
    env, io,
    process::{self, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

static ENTRY: OnceLock<&'static [&'static str]> = OnceLock::new();
static AVAILABLE: OnceLock<bool> = OnceLock::new();
const CHILD: &str = "MELLOW_TEXTURE_PROBE";
// An ordinary successful exit (including a test harness with zero matches)
// must not enable a driver that has never been exercised.
const READY: i32 = 73;

/// Register the current executable's probe entry point before starting
/// any helpers. The child exits here before opening a window or a profile.
pub fn install(args: &'static [&'static str]) {
    if env::var(CHILD).as_deref() == Ok("1")
        && !args.is_empty()
        && env::args_os().skip(1).eq(args.iter().copied())
    {
        process::exit(if mellow_surface::direct3d::probe().is_ok() {
            READY
        } else {
            1
        });
    }
    if !args.is_empty() {
        let _ = ENTRY.set(args);
    }
}

pub(super) fn available() -> bool {
    *AVAILABLE.get_or_init(|| {
        let ready = ENTRY
            .get()
            .is_some_and(|args| run_probe(args, Duration::from_secs(4)).unwrap_or(false));
        if !ready {
            eprintln!("Direct3D texture sharing unavailable. Sending pixel frames.");
        }
        ready
    })
}

fn run_probe(args: &[&str], timeout: Duration) -> io::Result<bool> {
    let dir = TemporaryHome::new("Graphics")?;
    let mut command = isolated(&env::current_exe()?, dir.path());
    command
        .args(args)
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut probe = Process::spawn(&mut command)?;
    let start = Instant::now();
    loop {
        if let Some(status) = probe.try_wait()? {
            return Ok(status.code() == Some(READY));
        }
        if start.elapsed() >= timeout {
            // Dropping Process also retires any children in the job.
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_completed_check_enables_shared_textures() -> io::Result<()> {
        if env::var(CHILD).as_deref() == Ok("1") {
            match env::args().next_back().as_deref() {
                Some("passed") => process::exit(READY),
                Some("failed") => process::exit(3),
                Some("stalled") => thread::sleep(Duration::from_secs(30)),
                _ => {}
            }
            return Ok(());
        }
        let name = "pipe::texture_probe::tests::only_a_completed_check_enables_shared_textures";
        let run = |mode: &str, secs| run_probe(&["--exact", name, mode], Duration::from_secs(secs));
        assert!(run("passed", 5)?);
        assert!(!run("failed", 5)?);
        assert!(!run("normal", 5)?);
        let start = Instant::now();
        assert!(!run("stalled", 1)?);
        assert!(start.elapsed() < Duration::from_secs(6));
        Ok(())
    }
}
