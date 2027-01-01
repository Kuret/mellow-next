//! Runtime-to-runtime tests. The older helper predates the shared rules message.
use super::*;
use mellow_blocking::{Flavor, Source, Target, Trust, compile};
use mellow_surface::{Packet, ProfileCommand as P, ProfileReply, RulesUpdate};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

struct Browser {
    child: Child,
    _home: tempfile::TempDir,
    events: mpsc::Receiver<Packet>,
}
impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(mut input) = self.child.stdin.take() {
            let _ = P::Shutdown.write(&mut input);
        }
        let start = Instant::now();
        while self.child.try_wait().ok() == Some(None) && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Browser {
    fn start(binary: &Path, mode: &str, store: &Path, rules: &str, stop: &str) -> Result<Self> {
        let home = tempfile::tempdir()?;
        let binary = binary.canonicalize()?;
        let mut command = Command::new(&binary);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LD_LIBRARY_PATH", binary.parent().unwrap())
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .env("MELLOW_HOST_HOME", home.path())
            .env("MELLOW_MODE", mode)
            .env("MELLOW_PROFILE", "1")
            .env("MELLOW_SITES", store)
            .args([
                "--ozone-platform=headless",
                "--disable-gpu",
                "--disable-background-networking",
                "--no-first-run",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let update = if mode == mellow_surface::WEB_PROTOCOL {
            let library = env::var_os(mellow_surface::LIBRARY)
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../resources/ublock/library.json")
                });
            let compiled = compile(
                Target {
                    flavor: Flavor::Chromium,
                    mobile: false,
                },
                &[
                    Source {
                        id: "fixture",
                        text: rules,
                        trust: Trust::Standard,
                        stop: false,
                    },
                    Source {
                        id: "stop",
                        text: stop,
                        trust: Trust::Standard,
                        stop: true,
                    },
                ],
            )?;
            let base = compiled
                .sha256
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            fs::write(home.path().join(format!("{base}.rules")), compiled.bytes)?;
            command
                .env(mellow_surface::RULES_DIR, home.path())
                .env(mellow_surface::LIBRARY, library);
            Some(RulesUpdate {
                generation: 1,
                base,
                overlay: Default::default(),
                lists: vec![],
            })
        } else {
            None
        };
        let mut child = command.spawn()?;
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(reply)) = ProfileReply::read(&mut output) {
                if let Some(packet @ (Packet::Prepared | Packet::Event(_))) = reply.packet
                    && send.send(packet).is_err()
                {
                    break;
                }
            }
        });
        let mut browser = Self {
            child,
            _home: home,
            events,
        };
        if let Some(update) = update {
            browser.send(P::Rules(update))?;
        }
        browser.send(P::Prepare(1.try_into()?))?;
        ensure!(matches!(
            browser.events.recv_timeout(Duration::from_secs(15))?,
            Packet::Prepared
        ));
        Ok(browser)
    }

    fn send(&mut self, message: P) -> Result<()> {
        message.write(self.child.stdin.as_mut().unwrap())
    }
    fn open(&mut self, url: String) -> Result<()> {
        self.send(P::Open {
            id: 1.try_into()?,
            size: Size::new(480, 360),
            url,
            shield: true,
            filtering: None,
            linked: false,
        })
    }
    fn wait(&self, mut test: impl FnMut(&E) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            let packet = self
                .events
                .recv_timeout(Duration::from_secs(12).saturating_sub(start.elapsed()))?;
            if let Packet::Event(event) = packet {
                if matches!(
                    event,
                    E::Title { .. }
                        | E::Filtering { .. }
                        | E::Version(_)
                        | E::Stopped { .. }
                        | E::RulesApplied(_)
                ) {
                    eprintln!("{event:?}");
                }
                if test(&event) {
                    return Ok(());
                }
            }
        }
    }
}

fn extension_files(profile: &Path) -> Result<Vec<(PathBuf, u64, std::time::SystemTime)>> {
    let mut files = vec![];
    let root = profile.join("Default/Local Extension Settings");
    if root.exists() {
        for sub in fs::read_dir(root)? {
            for entry in fs::read_dir(sub?.path())? {
                let entry = entry?;
                let meta = entry.metadata()?;
                files.push((entry.path(), meta.len(), meta.modified()?));
            }
        }
    }
    files.sort();
    Ok(files)
}

#[test]
#[ignore = "Requires previous Linux stock and patched CEF helpers"]
fn stock_retains_both_storage_formats_through_two_restarts() -> Result<()> {
    let site = Site::new(String::new())?;
    for (key, mode) in [
        ("MELLOW_PRIOR_PATCHED", "MellowNext-Web-v31-ubo"),
        ("MELLOW_PRIOR_STOCK", "MellowNext-Web-v25"),
    ] {
        let dir = tempfile::tempdir()?;
        let profile = dir.path().join(if key.ends_with("PATCHED") {
            "chromium-ubo"
        } else {
            "chromium"
        });
        fs::create_dir(&profile)?;
        let mut previous = Browser::start(Path::new(&env::var(key)?), mode, &profile, "", "")?;
        previous.open(format!("{}/write-saved", site.origin))?;
        previous.wait(|e|matches!(e,E::Title{title,..} if title=="Ready cookie local page index cache worker"))?;
        drop(previous);
        let before = extension_files(&profile)?;
        if key.ends_with("PATCHED") {
            ensure!(!before.is_empty());
        }
        for _ in 0..2 {
            let mut next = Browser::start(
                Path::new(&env::var("MELLOW_CEF_OSR")?),
                mellow_surface::WEB_PROTOCOL,
                &profile,
                "||ads.example.test^",
                "||malicious.example.test^",
            )?;
            next.open(format!("{}/read-state", site.origin))?;
            next.wait(|e| matches!(e, E::RulesApplied(1)))?;
            next.wait(|e|matches!(e,E::Title{title,..} if title=="Ready cookie local - index cache worker"))?;
            drop(next);
            assert_eq!(extension_files(&profile)?, before);
        }
    }
    Ok(())
}
