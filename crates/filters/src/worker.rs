//! Lists are parsed and compiled outside the shell. A list that hangs or
//! crashes the parser costs one process and leaves the last good rules in use.
//! The phones cannot start such a process and use a thread instead.
use crate::store::{self, digest};
use anyhow::{Context, Result, anyhow, bail, ensure};
use mellow_blocking::{CompileError, Compiled, Flavor, Source, Summary, Target, Trust, WebKitList};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

/// The time one job may take.
pub(crate) const LIMIT: Duration = Duration::from_secs(60);
const FLAG: &str = "--compile-filter-lists";
const REPLY: &str = "reply.json";
const REPLY_LIMIT: u64 = 16 * 1024 * 1024;

/// The part of `mellow-blocking` that reads untrusted text.
pub(crate) trait Rules: Send + Sync {
    fn inspect(&self, text: &str, trust: Trust) -> Summary;
    fn compile(&self, target: Target, sources: &[Source<'_>]) -> Result<Compiled, CompileError>;
    fn webkit(
        &self,
        target: Target,
        sources: &[Source<'_>],
        rules: &str,
    ) -> Result<Vec<WebKitList>, CompileError>;
    fn ladybird(&self, target: Target, sources: &[Source<'_>]) -> String;
}

pub(crate) struct Core;

impl Rules for Core {
    fn inspect(&self, text: &str, trust: Trust) -> Summary {
        mellow_blocking::inspect(text, trust)
    }
    fn compile(&self, target: Target, sources: &[Source<'_>]) -> Result<Compiled, CompileError> {
        mellow_blocking::compile(target, sources)
    }
    fn webkit(
        &self,
        target: Target,
        sources: &[Source<'_>],
        rules: &str,
    ) -> Result<Vec<WebKitList>, CompileError> {
        mellow_blocking::webkit_lists(target, sources, rules)
    }
    fn ladybird(&self, target: Target, sources: &[Source<'_>]) -> String {
        mellow_blocking::ladybird_text(target, sources)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Output {
    /// Count the rules of one new list and try to compile it alone.
    Inspect,
    /// The base file for `mellow_blocking::Base`.
    Rules,
    /// Plain text for Ladybird's own blocker.
    Text,
    /// JSON for WebKit's content rule lists.
    WebKit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Input {
    pub id: String,
    pub path: PathBuf,
    pub sha256: String,
    pub trusted: bool,
    pub stop: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Job {
    pub output: Output,
    flavor: u8,
    mobile: bool,
    pub inputs: Vec<Input>,
    /// The owner's rules, for WebKit only.
    pub rules: String,
    /// A new folder for the results.
    dir: PathBuf,
}

const FLAVORS: [Flavor; 4] = [
    Flavor::Chromium,
    Flavor::Gecko,
    Flavor::WebKit,
    Flavor::Ladybird,
];

impl Job {
    pub fn new(output: Output, target: Target, inputs: Vec<Input>, rules: String) -> Self {
        let flavor = FLAVORS.iter().position(|flavor| *flavor == target.flavor);
        Self {
            output,
            flavor: flavor.expect("all flavours are listed") as u8,
            mobile: target.mobile,
            inputs,
            rules,
            dir: PathBuf::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Counts {
    pub network: u32,
    pub cosmetic: u32,
    pub scriptlets: u32,
    pub needs_trust: u32,
    pub unsupported: u32,
}

impl Counts {
    pub fn usable(self) -> u32 {
        self.network
            .saturating_add(self.cosmetic)
            .saturating_add(self.scriptlets)
    }
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Counts {
        counts: Counts,
        errors: Vec<(u32, String)>,
    },
    /// Names in the folder of the job.
    Files(Vec<String>),
    /// These texts do not match their checksum.
    Damaged(Vec<String>),
    Directive {
        id: String,
        line: u32,
    },
    Failed(String),
}

pub(crate) enum Done {
    Counts(Counts, Vec<(u32, String)>),
    /// The files are deleted with the folder unless they are moved out.
    Files(TempDir, Vec<String>),
    Damaged(Vec<String>),
}

/// Does the work, in the child process or on the thread.
fn perform(job: &Job, rules: &dyn Rules) -> Reply {
    attempt(job, rules).unwrap_or_else(|error| Reply::Failed(error.to_string()))
}

fn attempt(job: &Job, rules: &dyn Rules) -> Result<Reply> {
    let target = Target {
        flavor: *FLAVORS
            .get(job.flavor as usize)
            .context("No such flavour.")?,
        mobile: job.mobile,
    };
    let mut texts = Vec::new();
    let mut damaged = Vec::new();
    for input in &job.inputs {
        match store::read_list(&input.path, &input.sha256) {
            Ok(text) => texts.push(text),
            Err(_) => damaged.push(input.id.clone()),
        }
    }
    if !damaged.is_empty() {
        return Ok(Reply::Damaged(damaged));
    }
    let mut sources: Vec<_> = job
        .inputs
        .iter()
        .zip(&texts)
        .map(|(input, text)| Source {
            id: &input.id,
            text,
            trust: trust(input.trusted),
            stop: input.stop,
        })
        .collect();
    if sources.is_empty() {
        // The owner switched every list off. Their own rules still need a
        // base, and the compiler refuses an empty one.
        sources.push(Source {
            id: "none",
            text: "||no-lists.invalid^\n",
            trust: Trust::Standard,
            stop: false,
        });
    }
    let write = |name: String, bytes: &[u8]| -> Result<String> {
        let mut file = File::create_new(job.dir.join(&name))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(name)
    };
    Ok(match job.output {
        Output::Inspect => {
            let source = sources[0];
            let summary = rules.inspect(source.text, source.trust);
            // Rules that count well can still break the compiler. Find out
            // now, before this list can hold back every other one.
            match rules.compile(target, &sources) {
                Ok(_) | Err(CompileError::Empty) => {}
                Err(CompileError::Directive { id, line }) => {
                    return Ok(Reply::Directive { id, line });
                }
                Err(error) => return Err(error.into()),
            }
            Reply::Counts {
                counts: Counts {
                    network: summary.network,
                    cosmetic: summary.cosmetic,
                    scriptlets: summary.scriptlets,
                    needs_trust: summary.needs_trust,
                    unsupported: summary.unsupported,
                },
                errors: summary
                    .errors
                    .into_iter()
                    .map(|e| (e.line, e.reason))
                    .collect(),
            }
        }
        Output::Rules => {
            let compiled = rules.compile(target, &sources)?;
            let sha256 = digest(&compiled.bytes);
            ensure!(
                sha256 == hex::encode(compiled.sha256),
                "The checksum is wrong."
            );
            Reply::Files(vec![write(format!("{sha256}.rules"), &compiled.bytes)?])
        }
        Output::Text => {
            let text = rules.ladybird(target, &sources);
            ensure!(!text.is_empty(), "No rules are left for Ladybird.");
            Reply::Files(vec![write(
                format!("{}.txt", digest(text.as_bytes())),
                text.as_bytes(),
            )?])
        }
        Output::WebKit => {
            let lists = rules.webkit(target, &sources, &job.rules)?;
            ensure!(!lists.is_empty(), "No rules are left for WebKit.");
            let mut names = Vec::new();
            for list in &lists {
                let name = format!("{}.json", digest(list.json.as_bytes()));
                if !names.contains(&name) {
                    names.push(write(name, list.json.as_bytes())?);
                }
            }
            Reply::Files(names)
        }
    })
}

pub(crate) fn trust(trusted: bool) -> Trust {
    if trusted {
        Trust::Trusted
    } else {
        Trust::Standard
    }
}

static READY: AtomicBool = AtomicBool::new(false);

/// Call this on the first line of `main` in every desktop program that opens
/// a [`crate::Manager`]:
///
/// ```no_run
/// # use std::process::ExitCode;
/// fn main() -> ExitCode {
///     if let Some(code) = mellow_filters::worker() {
///         return code;
///     }
///     // The program itself.
/// #   ExitCode::SUCCESS
/// }
/// ```
///
/// The program starts itself again to compile lists. In that process this
/// does the work and returns the exit code. Everywhere else it returns None.
/// `Manager::open` fails on a desktop when this was not called.
pub fn worker() -> Option<ExitCode> {
    READY.store(true, Ordering::Relaxed);
    let mut args = std::env::args_os().skip(1);
    (args.next()? == FLAG).then(|| child(&Core))
}

/// The child process. The job arrives on standard input.
pub(crate) fn child(rules: &dyn Rules) -> ExitCode {
    // The parent normally stops us. It may be gone.
    thread::spawn(|| {
        thread::sleep(LIMIT + Duration::from_secs(5));
        std::process::exit(124);
    });
    let run = || -> Result<()> {
        let mut job = Vec::new();
        std::io::stdin().take(REPLY_LIMIT).read_to_end(&mut job)?;
        let job: Job = serde_json::from_slice(&job)?;
        let reply = serde_json::to_vec(&perform(&job, rules))?;
        fs::write(job.dir.join(REPLY), reply)?;
        Ok(())
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// How to start the child.
#[derive(Clone)]
pub(crate) struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
}

#[derive(Clone)]
pub(crate) enum Compiler {
    Process(Launch),
    Thread {
        rules: Arc<dyn Rules>,
        /// One job at a time, which also bounds the memory on a phone.
        turn: Arc<Mutex<()>>,
        /// A thread cannot be stopped. While one hangs, later jobs fail at
        /// once instead of adding more of them.
        stuck: Arc<AtomicBool>,
    },
}

impl Compiler {
    /// The one for this platform.
    pub fn platform() -> Result<Self> {
        if cfg!(any(target_os = "android", target_os = "ios")) {
            return Ok(Self::thread(Arc::new(Core)));
        }
        ensure!(
            READY.load(Ordering::Relaxed),
            "Call mellow_filters::worker() first in main."
        );
        // An update may replace our file while we run. On Linux this name
        // still means the version that is running.
        let program = if cfg!(target_os = "linux") {
            PathBuf::from("/proc/self/exe")
        } else {
            std::env::current_exe()?
        };
        Ok(Self::Process(Launch {
            program,
            args: vec![FLAG.into()],
            env: Vec::new(),
        }))
    }

    pub fn thread(rules: Arc<dyn Rules>) -> Self {
        Self::Thread {
            rules,
            turn: Arc::default(),
            stuck: Arc::default(),
        }
    }

    /// Blocks for at most `limit`. `stop` ends it earlier.
    pub fn run(
        &self,
        mut job: Job,
        rules: &Path,
        limit: Duration,
        stop: &AtomicBool,
    ) -> Result<Done> {
        let dir = tempfile::Builder::new().prefix(".tmp").tempdir_in(rules)?;
        job.dir = dir.path().to_owned();
        let reply = match self {
            Self::Process(launch) => {
                launch.run(&job, limit, stop)?;
                let mut reply = Vec::new();
                File::open(dir.path().join(REPLY))?
                    .take(REPLY_LIMIT)
                    .read_to_end(&mut reply)?;
                serde_json::from_slice(&reply)?
            }
            Self::Thread { rules, turn, stuck } => {
                let _turn = turn.lock().unwrap_or_else(|error| error.into_inner());
                on_thread(job, rules, stuck, limit)?
            }
        };
        Ok(match reply {
            Reply::Counts { counts, errors } => Done::Counts(counts, errors),
            Reply::Damaged(ids) => Done::Damaged(ids),
            Reply::Directive { id, line } => {
                return Err(CompileError::Directive { id, line }.into());
            }
            Reply::Failed(error) => bail!(error),
            Reply::Files(names) => {
                // The child read untrusted text. Accept only plain names.
                let plain = |name: &String| {
                    Path::new(name)
                        .file_name()
                        .is_some_and(|last| last == name.as_str())
                        && !name.starts_with('.')
                };
                ensure!(
                    !names.is_empty() && names.iter().all(plain),
                    "A file name is wrong."
                );
                Done::Files(dir, names)
            }
        })
    }
}

impl Launch {
    fn run(&self, job: &Job, limit: Duration, stop: &AtomicBool) -> Result<()> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .envs(self.env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let start = Instant::now();
        let mut child = command.spawn()?;
        let mut input = child.stdin.take().context("The compiler has no input.")?;
        let job = serde_json::to_vec(job)?;
        // A child that never reads must not hold us. Its end closes the pipe.
        let writer = thread::spawn(move || input.write_all(&job));
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break Ok(()),
                Ok(Some(_)) => {
                    break Err(anyhow!("Compiling the filter lists stopped unexpectedly."));
                }
                Ok(None) if start.elapsed() >= limit => {
                    break Err(anyhow!("Compiling the filter lists took too long."));
                }
                Ok(None) if stop.load(Ordering::Relaxed) => break Err(anyhow!("Closing.")),
                Ok(None) => thread::sleep(Duration::from_millis(5)),
                Err(error) => break Err(error.into()),
            }
        };
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = writer.join();
        result
    }
}

fn on_thread(
    job: Job,
    rules: &Arc<dyn Rules>,
    stuck: &Arc<AtomicBool>,
    limit: Duration,
) -> Result<Reply> {
    ensure!(
        !stuck.load(Ordering::Acquire),
        "An earlier compile of the filter lists never finished."
    );
    let (send, receive) = mpsc::channel();
    let (rules, ended) = (rules.clone(), stuck.clone());
    thread::Builder::new()
        .name("filter compiler".into())
        .spawn(move || {
            let reply = catch_unwind(AssertUnwindSafe(|| perform(&job, &*rules)));
            if send.send(reply).is_err() {
                // Nobody waited any longer, but it did end.
                ended.store(false, Ordering::Release);
            }
        })?;
    match receive.recv_timeout(limit) {
        Ok(Ok(reply)) => Ok(reply),
        Ok(Err(_)) => bail!("Compiling the filter lists stopped unexpectedly."),
        Err(_) => {
            stuck.store(true, Ordering::Release);
            bail!("Compiling the filter lists took too long.")
        }
    }
}
