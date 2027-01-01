//! Lists the accounts that 1Password CLI knows on this device, once, when a
//! person asks for it. The command is fixed and reads no vault. Nothing here
//! is logged or stored, and the caller drops the list with its panel.
use crate::worker::Permit;
use mellow_host::{PasswordProcess, trusted_program};
use serde::Deserialize;
use std::{
    io::Read,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Where 1Password's packages and its installation guide put the program.
/// PATH is never searched.
#[cfg(target_os = "linux")]
const PROGRAMS: &[&str] = &["/usr/bin/op", "/usr/local/bin/op"];
#[cfg(target_os = "macos")]
const PROGRAMS: &[&str] = &["/usr/local/bin/op", "/opt/homebrew/bin/op"];
#[cfg(windows)]
const PROGRAMS: &[&str] = &[r"C:\Program Files\1Password CLI\op.exe"];
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
const PROGRAMS: &[&str] = &[];

/// Without a cache, the program also leaves no daemon behind.
const LIST: &[&str] = &[
    "account",
    "list",
    "--format",
    "json",
    "--cache=false",
    "--no-color",
];
const TIME: Duration = Duration::from_secs(30);
const BYTES: u64 = 64 * 1024;
const MOST: usize = 32;

/// Personal data, so without `Debug`.
pub struct Account {
    /// What the SDK accepts in place of an account name.
    pub id: String,
    pub address: String,
    pub email: String,
}

#[derive(Default)]
pub struct Accounts {
    pub list: Vec<Account>,
    /// Some entries were unreadable or didn't identify one user.
    pub skipped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Missing,
    Busy,
    Timeout,
    Failed,
}
type Outcome = Result<Accounts, Problem>;

/// Dropping it stops the program.
pub struct Search {
    stop: Arc<AtomicBool>,
    result: mpsc::Receiver<Outcome>,
}

impl Search {
    pub fn start() -> Result<Self, Problem> {
        // The program can lead to a 1Password prompt. Show one at a time.
        let permit = Permit::take().map_err(|_| Problem::Busy)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (send, result) = mpsc::channel();
        let stopped = stop.clone();
        // On Linux this thread must outlive the program it starts.
        thread::Builder::new()
            .name("accounts".into())
            .spawn(move || {
                let found = PROGRAMS
                    .iter()
                    .find_map(|path| trusted_program(Path::new(path)))
                    .ok_or(Problem::Missing)
                    .and_then(|program| run(&program, LIST, TIME, &stopped))
                    .and_then(|bytes| parse(&bytes));
                drop(permit);
                let _ = send.send(found);
            })
            .map_err(|_| Problem::Failed)?;
        Ok(Self { stop, result })
    }

    pub fn try_recv(&self) -> Option<Outcome> {
        match self.result.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Problem::Failed)),
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn run(
    program: &Path,
    args: &[&str],
    time: Duration,
    stop: &AtomicBool,
) -> Result<Vec<u8>, Problem> {
    const STEP: Duration = Duration::from_millis(25);
    let until = Instant::now() + time;
    let check = || {
        if stop.load(Ordering::Acquire) {
            Err(Problem::Failed)
        } else if Instant::now() >= until {
            Err(Problem::Timeout)
        } else {
            Ok(())
        }
    };
    check()?;
    // Every return drops the process, which ends its whole group.
    let (mut process, reader, writer) =
        PasswordProcess::start_with(program, args).map_err(|_| Problem::Failed)?;
    drop(writer);
    let (send, output) = mpsc::channel();
    thread::Builder::new()
        .name("accounts output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let read = reader.take(BYTES + 1).read_to_end(&mut bytes);
            let _ = send.send(read.map(|_| bytes));
        })
        .map_err(|_| Problem::Failed)?;
    let bytes = loop {
        match output.recv_timeout(STEP) {
            Ok(Ok(bytes)) if bytes.len() as u64 <= BYTES => break bytes,
            Err(mpsc::RecvTimeoutError::Timeout) => check()?,
            _ => return Err(Problem::Failed),
        }
    };
    loop {
        match process.succeeded() {
            Ok(Some(true)) => return Ok(bytes),
            Ok(None) => {
                check()?;
                thread::sleep(STEP);
            }
            _ => return Err(Problem::Failed),
        }
    }
}

/// An account ID, as opposed to a name that a person typed.
pub fn is_id(text: &str) -> bool {
    text.len() == 26
        && text
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn parse(bytes: &[u8]) -> Outcome {
    #[derive(Deserialize)]
    struct Entry {
        url: String,
        email: String,
        account_uuid: String,
    }
    if bytes.trim_ascii().is_empty() {
        return Ok(Accounts::default());
    }
    let entries: Option<Vec<serde_json::Value>> =
        serde_json::from_slice(bytes).map_err(|_| Problem::Failed)?;
    let entries = entries.unwrap_or_default();
    let total = entries.len();
    let mut list: Vec<Account> = entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<Entry>(entry).ok())
        .map(|entry| Account {
            address: entry
                .url
                .trim_start_matches("https://")
                .trim_end_matches('/')
                .to_owned(),
            email: entry.email,
            id: entry.account_uuid,
        })
        .filter(|a| {
            let host = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':');
            is_id(&a.id)
                && (1..=255).contains(&a.address.len())
                && a.address.chars().all(host)
                && (1..=255).contains(&a.email.len())
                && !a.email.chars().any(char::is_control)
        })
        .collect();
    // The ID can't tell two users of one account apart. Offer neither, rather
    // than show one person's email and connect as the other.
    let ids: Vec<_> = list.iter().map(|a| a.id.clone()).collect();
    list.retain(|a| ids.iter().filter(|id| **id == a.id).count() == 1);
    list.truncate(MOST);
    Ok(Accounts {
        skipped: list.len() != total,
        list,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAA2";
    const B: &str = "BBBBBBBBBBBBBBBBBBBBBBBBB3";

    fn entry(id: &str, email: &str) -> String {
        format!(
            r#"{{"url":"https://team.example.test/","email":"{email}","user_uuid":"U","account_uuid":"{id}","shorthand":"x"}}"#
        )
    }
    fn read(entries: &[String]) -> Accounts {
        parse(format!("[{}]", entries.join(",")).as_bytes())
            .ok()
            .unwrap()
    }

    #[test]
    fn the_command_only_lists_accounts() {
        assert_eq!(LIST[..2], ["account", "list"]);
        assert!(!LIST.iter().any(|a| a.contains("session")));
        for path in PROGRAMS {
            assert!(Path::new(path).is_absolute());
        }
    }

    #[test]
    fn accounts_keep_only_what_the_chooser_needs() {
        let found = read(&[entry(A, "a@example.test"), entry(B, "b@example.test")]);
        assert!(!found.skipped && found.list.len() == 2);
        assert!(found.list[0].id == A && found.list[1].id == B);
        assert!(found.list[0].address == "team.example.test");
        assert!(found.list[0].email == "a@example.test");
    }

    #[test]
    fn no_accounts_is_not_an_error() {
        for text in ["", "\n", "[]", "null"] {
            let found = parse(text.as_bytes()).ok().unwrap();
            assert!(found.list.is_empty() && !found.skipped);
        }
        for text in ["{}", "[", "Enter your password", "[] []"] {
            assert!(parse(text.as_bytes()).is_err());
        }
    }

    #[test]
    fn unusable_entries_are_left_out_and_reported() {
        let found = read(&[
            entry("short", "a@example.test"),
            entry(&A.to_lowercase(), "a@example.test"),
            entry(A, ""),
            r#"{"account_uuid":1}"#.into(),
            entry(B, "b@example.test"),
        ]);
        assert!(found.skipped && found.list.len() == 1 && found.list[0].id == B);
        // Two users of the same account can't be told apart by its ID.
        let found = read(&[entry(A, "a@example.test"), entry(A, "b@example.test")]);
        assert!(found.skipped && found.list.is_empty());
    }

    #[test]
    fn a_long_list_is_cut_off() {
        let many: Vec<_> = (0..40)
            .map(|i| entry(&format!("{i:026}"), "a@example.test"))
            .collect();
        let found = read(&many);
        assert!(found.skipped && found.list.len() == MOST);
    }

    #[cfg(unix)]
    fn script(text: &str, time: Duration, stop: &AtomicBool) -> Result<Vec<u8>, Problem> {
        run(Path::new("/bin/sh"), &["-c", text], time, stop)
    }

    #[cfg(unix)]
    #[test]
    fn output_counts_only_after_a_clean_exit() {
        let go = AtomicBool::new(false);
        let time = Duration::from_secs(10);
        assert_eq!(script("printf '[]'", time, &go), Ok(b"[]".to_vec()));
        assert_eq!(
            script("printf '[]'; exit 1", time, &go),
            Err(Problem::Failed)
        );
        // Input is closed, so a question can't wait for an answer.
        assert_eq!(
            script("read x || printf '[]'", time, &go),
            Ok(b"[]".to_vec())
        );
        assert_eq!(
            run(Path::new("/nonexistent/op"), LIST, time, &go),
            Err(Problem::Failed)
        );
    }

    #[cfg(unix)]
    #[test]
    fn time_output_and_closing_the_panel_all_end_the_program() {
        let go = AtomicBool::new(false);
        let started = Instant::now();
        let brief = Duration::from_millis(200);
        assert_eq!(script("sleep 30", brief, &go), Err(Problem::Timeout));
        // Also after the output has ended.
        assert_eq!(
            script("exec >&-; sleep 30", brief, &go),
            Err(Problem::Timeout)
        );
        let long = Duration::from_secs(30);
        assert_eq!(
            script("while :; do echo synthetic; done", long, &go),
            Err(Problem::Failed)
        );
        let stop = Arc::new(AtomicBool::new(false));
        let later = stop.clone();
        let closer = thread::spawn(move || {
            thread::sleep(brief);
            later.store(true, Ordering::Release);
        });
        assert_eq!(script("sleep 30", long, &stop), Err(Problem::Failed));
        closer.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[cfg(unix)]
    #[test]
    fn credentials_in_the_environment_stay_behind() {
        let go = AtomicBool::new(false);
        let out = script("env", Duration::from_secs(10), &go).unwrap();
        let text = String::from_utf8(out).unwrap();
        for line in text.lines() {
            let key = line.split('=').next().unwrap();
            // A shell sets the last three itself.
            assert!(
                ["HOME", "XDG_RUNTIME_DIR", "TMPDIR", "PWD", "SHLVL", "_"].contains(&key),
                "unexpected variable"
            );
        }
    }
}
