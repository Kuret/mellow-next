use crate::Engine;
use anyhow::Result;
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
};

pub struct Browser(Child);

impl Browser {
    pub fn spawn(engine: Engine, binary: &Path, url: &str, home: &Path) -> Result<Self> {
        let mut command = Command::new(binary);
        command
            .current_dir(home)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .env("GDK_BACKEND", "wayland")
            .env("NO_AT_BRIDGE", "1");
        match engine {
            Engine::Gecko => {
                let profile = home.join("profile");
                fs::create_dir(&profile)?;
                fs::write(profile.join("user.js"), include_str!("prefs.js"))?;
                // Firefox's stock 500px minimum exceeds a typical split pane.
                fs::create_dir(profile.join("chrome"))?;
                fs::write(
                    profile.join("chrome/userChrome.css"),
                    ":root { --window-min-width: 160px !important; min-width: 160px !important; min-height: 120px !important; }",
                )?;
                command
                    .env("MOZ_ENABLE_WAYLAND", "1")
                    .env("MOZ_CRASHREPORTER_DISABLE", "1")
                    .args(["--no-remote", "--profile"])
                    .arg(&profile)
                    .args(["--kiosk", url]);
            }
            Engine::Chromium => {
                command
                    .args([
                        "--ozone-platform=wayland",
                        "--disable-gpu",
                        "--disable-background-networking",
                        "--no-first-run",
                        "--use-alloy-style",
                        "--hide-frame",
                    ])
                    .arg(format!("--url={url}"));
            }
            Engine::WebKit | Engine::Ladybird | Engine::ChromiumUblock => unreachable!(),
        }
        Ok(Self(command.spawn()?))
    }

    fn group(&self) -> Pid {
        Pid::from_raw(self.0.id() as i32)
    }
    pub fn status(&mut self) -> Result<Option<ExitStatus>> {
        Ok(self.0.try_wait()?)
    }
    pub fn freeze(&self, freeze: bool) -> Result<()> {
        killpg(
            self.group(),
            if freeze {
                Signal::SIGSTOP
            } else {
                Signal::SIGCONT
            },
        )?;
        Ok(())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = killpg(self.group(), Signal::SIGKILL);
            let _ = self.0.wait();
        }
    }
}
