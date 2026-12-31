//! Local diagnostics. The worker takes no account, browsing state, URL or
//! output path. A cancelled check must release its profiles before a retry.
#[cfg(any(test, all(target_os = "macos", feature = "mac-webkit")))]
pub(crate) mod restart;
mod run;
pub(crate) mod storage;
use mellow_host::RendererStatus;
use std::{
    sync::mpsc::{self, TryRecvError},
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Running,
    Cancelling,
    Cancelled,
    Finished,
    NoEngines,
    NoSite,
    Interrupted,
}

#[derive(Clone, Debug)]
struct Row {
    engine: &'static str,
    version: String,
    texture: bool,
    renderer: Option<RendererStatus>,
    stage: &'static str,
    result: Option<Result<(), &'static str>>,
}

impl Row {
    fn describe(&self) -> String {
        let version = &self.version;
        let name = self.engine;
        let label = if version.is_empty() {
            name.into()
        } else {
            format!("{name} {version}")
        };
        match self.result {
            None => format!("{label} · {}…", self.stage),
            Some(Ok(())) if name == "Ladybird" => {
                format!("{label} · Passed (IndexedDB lasts only this session)")
            }
            Some(Ok(())) if self.texture => format!("{label} · Passed (shared texture)"),
            Some(Ok(())) => format!("{label} · Passed"),
            Some(Err(reason)) => format!("{label} · Failed at {} ({reason})", self.stage),
        }
    }

    fn renderer_details(&self) -> Option<String> {
        let detail = match self.renderer? {
            RendererStatus::Unsupported => "Unavailable on this platform".to_string(),
            RendererStatus::Unavailable => "Couldn’t verify the renderer process".to_string(),
            #[cfg(target_os = "linux")]
            RendererStatus::Linux {
                count,
                no_new_privs,
                empty_caps,
                seccomp,
                added_filter,
            } => {
                let extra = match added_filter {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                };
                format!(
                    "processes={count}, NoNewPrivs={no_new_privs}, no effective capabilities={empty_caps}, seccomp filter={seccomp}, extra filter={extra}"
                )
            }
            #[cfg(target_os = "macos")]
            RendererStatus::Mac {
                page_sandboxed,
                helper_sandboxed,
            } => format!("macOS sandbox renderer={page_sandboxed}, helper={helper_sandboxed}"),
            #[cfg(windows)]
            RendererStatus::Windows {
                integrity,
                restricted,
                container,
            } => {
                let level = match integrity {
                    0..0x1000 => "untrusted",
                    0x1000..0x2000 => "low",
                    _ => "medium or higher",
                };
                format!(
                    "integrity={level} ({integrity}), restricted token={restricted}, AppContainer={container}"
                )
            }
        };
        Some(format!("{} · {detail}", self.engine))
    }

    fn set_version(&mut self, version: String) {
        // Only accept numeric release components. Don't copy arbitrary text
        // from the engine into a report someone might paste into a bug report.
        if version.len() <= 32
            && version
                .split('.')
                .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        {
            self.version = version;
        }
    }
}

enum Update {
    Progress(Row),
    End(State),
}

struct Worker {
    inbox: mpsc::Receiver<Update>,
    stop: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
pub struct Checks {
    state: State,
    worker: Option<Worker>,
    rows: Vec<Row>,
}

impl Checks {
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn passed(&self) -> bool {
        self.state == State::Finished
            && !self.rows.is_empty()
            && self.rows.iter().all(|row| row.result == Some(Ok(())))
    }

    /// Functional checks can run on a compatibility layer. Release checks
    /// additionally require evidence for both primary engines and any extras.
    fn renderer_baseline(&self) -> bool {
        self.passed()
            && ["Chromium", "Gecko"]
                .iter()
                .all(|engine| self.rows.iter().any(|row| row.engine == *engine))
            && self.rows.iter().all(|r| {
                r.renderer
                    .is_some_and(RendererStatus::has_baseline_restrictions)
            })
    }

    pub fn review_renderers(&self) -> bool {
        self.state == State::Finished
            && self.rows.iter().any(|row| {
                row.renderer.is_some_and(|s| {
                    s != RendererStatus::Unsupported && !s.has_baseline_restrictions()
                })
            })
    }

    pub fn summary(&self) -> String {
        match self.state {
            State::Idle => return "Mellow tests scrolling, typing and saved site data on local pages. It creates temporary profiles on disk. Results stay on this device.".into(),
            State::Running if self.rows.is_empty() => return "Starting local checks…".into(),
            State::Cancelling => return "Closing test pages…".into(),
            State::Cancelled => return "Checks cancelled.".into(),
            State::NoEngines => return "No browser engines found. Open Mellow Next from the extracted browser folder.".into(),
            State::NoSite => return "Couldn’t start the local test site.".into(),
            State::Interrupted => return "Engine checks stopped unexpectedly.".into(),
            State::Running | State::Finished => {}
        }
        let mut lines: Vec<_> = self.rows.iter().map(Row::describe).collect();
        if self.review_renderers() {
            lines.push("Check renderer restrictions. Choose Copy results for details.".into());
        }
        lines.join("\n")
    }

    pub fn report(&self) -> Option<String> {
        (self.worker.is_none() && !matches!(self.state, State::Idle | State::Cancelled)).then(
            || {
                let mut report = format!(
                    "Mellow Next · Engine checks · {} {}\nBuild {}\n{}",
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    mellow_session::build_label(),
                    self.summary()
                );
                let details: Vec<_> = self.rows.iter().filter_map(Row::renderer_details).collect();
                if !details.is_empty() {
                    report.push_str("\nRenderer restrictions on the test page\n");
                    report.push_str(&details.join("\n"));
                }
                report
            },
        )
    }

    pub fn start(&mut self) {
        if self.worker.is_some() {
            return;
        }
        self.rows.clear();
        let (send, inbox) = mpsc::channel();
        let (stop, cancelled) = oneshot::channel();
        let handle = std::thread::Builder::new()
            .name("engine-checks".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let progress = |row| {
                    let _ = send.send(Update::Progress(row));
                };
                let state = runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = cancelled => State::Cancelled,
                        state = run::engines(progress) => state,
                    }
                });
                let _ = send.send(Update::End(state));
            });
        if handle.is_err() {
            self.state = State::Interrupted;
        } else {
            self.worker = Some(Worker {
                inbox,
                stop: Some(stop),
            });
            self.state = State::Running;
        }
    }

    pub fn cancel(&mut self) {
        if let Some(worker) = &mut self.worker {
            worker.stop.take();
            self.state = State::Cancelling;
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut changed = false;
        loop {
            match worker.inbox.try_recv() {
                Ok(Update::Progress(row)) => {
                    if let Some(last) = self.rows.last_mut().filter(|v| v.engine == row.engine) {
                        *last = row;
                    } else {
                        self.rows.push(row);
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => return changed,
                result => {
                    self.state = match result {
                        Ok(Update::End(state)) => state,
                        _ => State::Interrupted,
                    };
                    self.worker = None;
                    return true;
                }
            }
        }
    }
}

pub fn command(require_renderers: bool) -> std::process::ExitCode {
    let mut checks = Checks::default();
    checks.start();
    while checks.worker.is_some() {
        checks.poll();
        std::thread::sleep(Duration::from_millis(25));
    }
    if let Some(report) = checks.report() {
        println!("{report}");
    }
    let acceptable = if require_renderers {
        checks.renderer_baseline()
    } else {
        checks.passed()
    };
    if mellow_host::wait_for_renderers(Duration::from_secs(8)) && acceptable {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> (Checks, mpsc::Sender<Update>, oneshot::Receiver<()>) {
        let (send, inbox) = mpsc::channel();
        let (stop, cancelled) = oneshot::channel();
        let checks = Checks {
            state: State::Running,
            worker: Some(Worker {
                inbox,
                stop: Some(stop),
            }),
            rows: vec![],
        };
        (checks, send, cancelled)
    }

    fn row(engine: &'static str) -> Row {
        Row {
            engine,
            version: String::new(),
            stage: "scroll down",
            texture: false,
            renderer: None,
            result: None,
        }
    }

    #[test]
    fn report_requires_every_engine_to_finish_and_never_includes_raw_renderer_text() {
        let (mut checks, send, _) = started();
        let mut first = row("Gecko");
        send.send(Update::Progress(first.clone())).unwrap();
        first.set_version("162.0.2".into());
        first.set_version("162.0\nhttps://private.test".into());
        first.set_version("1".repeat(33));
        first.result = Some(Err("timed out"));
        send.send(Update::Progress(first)).unwrap();
        let mut next = row("Chromium");
        next.result = Some(Ok(()));
        send.send(Update::Progress(next)).unwrap();
        assert!(checks.poll());
        assert!(!checks.poll());
        assert!(checks.report().is_none());
        send.send(Update::End(State::Finished)).unwrap();
        assert!(checks.poll());
        assert!(!checks.passed());
        assert_eq!(
            checks.summary(),
            "Gecko 162.0.2 · Failed at scroll down (timed out)\nChromium · Passed"
        );
        assert!(checks.report().unwrap().ends_with(&checks.summary()));
    }

    #[test]
    fn only_a_complete_nonempty_run_can_pass() {
        let (mut checks, send, _) = started();
        send.send(Update::End(State::Finished)).unwrap();
        checks.poll();
        assert!(!checks.passed());
        let mut row = row("Gecko");
        checks.rows.push(row.clone());
        assert!(!checks.passed());
        row.result = Some(Ok(()));
        checks.rows = vec![row];
        assert!(checks.passed());
        let (mut stopped, send, _) = started();
        drop(send);
        assert!(stopped.poll());
        assert_eq!(*stopped.state(), State::Interrupted);
        assert!(!stopped.passed());
    }

    #[test]
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    fn renderer_release_check_requires_both_engines_and_every_enabled_profile() {
        #[cfg(target_os = "linux")]
        let baseline = RendererStatus::Linux {
            count: 2,
            no_new_privs: true,
            empty_caps: true,
            seccomp: true,
            added_filter: Some(true),
        };
        #[cfg(target_os = "macos")]
        let baseline = RendererStatus::Mac {
            page_sandboxed: true,
            helper_sandboxed: false,
        };
        #[cfg(windows)]
        let baseline = RendererStatus::Windows {
            integrity: 0x1000,
            restricted: true,
            container: false,
        };
        let make = |name| {
            let mut r = row(name);
            r.renderer = Some(baseline);
            r.result = Some(Ok(()));
            r
        };
        let mut checks = Checks {
            state: State::Finished,
            worker: None,
            rows: vec![make("Gecko")],
        };
        assert!(checks.passed());
        assert!(!checks.renderer_baseline());
        checks.rows.push(make("Chromium"));
        assert!(checks.renderer_baseline());
        assert!(!checks.review_renderers());
        let report = checks.report().unwrap();
        assert!(report.contains("Renderer restrictions"));
        assert!(report.contains(&mellow_session::build_label()));
        assert!(!report.to_ascii_lowercase().contains("pid"));
        assert!(!report.contains("http"));
        checks.rows.push(make("optional"));
        checks.rows[2].renderer = Some(RendererStatus::Unavailable);
        assert!(checks.passed());
        assert!(!checks.renderer_baseline());
        assert!(checks.review_renderers());
        assert!(checks.report().unwrap().contains("verify the renderer"));
        checks.rows[2].renderer = Some(RendererStatus::Unsupported);
        assert!(!checks.renderer_baseline());
        checks.rows[2].renderer = Some(baseline);
        checks.rows[1].result = Some(Err("stopped"));
        assert!(!checks.renderer_baseline());
    }

    #[test]
    fn cancellation_keeps_the_worker_slot_until_profiles_are_released() {
        let (mut checks, send, mut cancelled) = started();
        checks.cancel();
        assert_eq!(
            cancelled.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
        checks.start();
        assert_eq!(*checks.state(), State::Cancelling);
        send.send(Update::End(State::Cancelled)).unwrap();
        checks.poll();
        assert_eq!(*checks.state(), State::Cancelled);
        assert!(checks.worker.is_none());
        assert!(checks.report().is_none());
    }
}
