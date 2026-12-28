//! Offline fixture only. Report which child belongs to the pinned
//! extension. The host test can then stop it without touching a web
//! renderer. No test code or diagnostic file in the shipping binary.
#[cfg(target_os = "linux")]
#[path = "../src/worker.rs"]
mod worker;

#[cfg(target_os = "linux")]
mod reload {
    use cef::*;
    use std::{fs, path::PathBuf};

    // The test opens this exact first-party extension page. Never evaluate
    // code in a website, even if its title or URL resembles the dashboard.
    const DASHBOARD: &str = "chrome-extension://mnmnfblalbjhemldbmfclgnlgbefmlkb/dashboard.html";

    wrap_task! {
        struct Request {
            marker: PathBuf,
        }

        impl Task {
            fn execute(&self) {
                // Three views plus the startup check in a fresh process.
                // Match the exact privileged page, never rely on tab order.
                for id in 1..=16 {
                    let Some(browser) = browser_host_get_browser_by_identifier(id) else { continue };
                    let Some(frame) = browser.main_frame() else { continue };
                    let url = CefString::from(&frame.url()).to_string();
                    if url.split('#').next() != Some(DASHBOARD) { continue }
                    frame.execute_java_script(Some(&CefString::from("chrome.runtime.reload()")), None, 0);
                    let _ = fs::write(&self.marker, b"sent");
                    return;
                }
            }
        }
    }

    pub(super) fn schedule(marker: PathBuf) {
        post_task(ThreadId::UI, Some(&mut Request::new(marker)));
    }
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use std::{env, fs, path::PathBuf, thread, time::Duration};

    if !env::args_os().any(|arg| arg.as_encoded_bytes().starts_with(b"--type=")) {
        let home = PathBuf::from(env::var_os("MELLOW_HOST_HOME").expect("temporary home"));
        let library = libloading::os::unix::Library::this();
        // SAFETY: this read-only symbol is linked for the process lifetime.
        // It returns the verified background process ID from any thread.
        let read = unsafe {
            *library.get::<unsafe extern "C" fn() -> i32>(b"cef_mellow_background_v1\0")?
        };
        thread::spawn(move || {
            loop {
                // SAFETY: the CEF library owns the atomic load, as above.
                let pid = unsafe { read() };
                if pid > 0 {
                    let marker = home.join("observed-part");
                    fs::write(&marker, format!("{} {pid}", std::process::id())).unwrap();
                    fs::rename(marker, home.join("observed")).unwrap();
                    // Only the isolated host test can request the fixed
                    // action. The private command file contains no script.
                    let trigger = home.join("reload");
                    while !trigger.exists() {
                        thread::sleep(Duration::from_millis(10));
                    }
                    reload::schedule(
                        home.parent()
                            .unwrap()
                            .join(format!("reload-{}", std::process::id())),
                    );
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
    }
    let args = cef::args::Args::new();
    let code = worker::start(args.as_main_args(), std::ptr::null_mut())?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
