//! Gecko's chrome process connects once at startup. The listener is dropped
//! before the first navigation. No debugging or automation service is enabled.
mod saved;
mod scale;
use super::{Connection, Process, isolated};
use anyhow::{Result, bail, ensure};
use rand::{Rng, distributions::Alphanumeric, rngs::OsRng};
pub(super) use saved::Saved;
pub(super) use scale::Monitor;
use std::{
    fs,
    io::{self, Read},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub(super) fn compositor_requested() -> bool {
    std::env::var("MELLOW_GECKO_COMPOSITOR").as_deref() == Ok("1")
}

const TOKEN_LEN: usize = 48;
const LIMIT: Duration = Duration::from_secs(18);

fn authenticate(socket: &mut TcpStream, token: &str) -> io::Result<bool> {
    // Winsock can carry the nonblocking listener's mode onto the accepted
    // stream. Both the bounded handshake and the packet reader need blocking I/O.
    socket.set_nonblocking(false)?;
    let mut bytes = [0; TOKEN_LEN];
    let deadline = Instant::now() + Duration::from_millis(300);
    let mut rest = bytes.as_mut_slice();
    while !rest.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        socket.set_read_timeout(Some(remaining))?;
        let n = socket.read(rest)?;
        if n == 0 {
            return Ok(false);
        }
        rest = &mut rest[n..];
    }
    socket.set_read_timeout(None)?;
    Ok(bool::from(bytes.ct_eq(token.as_bytes())))
}

#[cfg(windows)]
type Graphics = std::sync::OnceLock<std::sync::Mutex<mellow_surface::direct3d::Imports>>;

#[cfg(windows)]
fn negotiate_textures(child: &Process, stream: &mut TcpStream, graphics: &Graphics) -> Result<()> {
    use std::{io::Write, sync::Mutex};

    // Only the authenticated v5 profile sends this preamble. There is
    // no PID or handle exchange with a page, Preview or protected Space.
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut pid = [0; 4];
    stream.read_exact(&mut pid)?;
    stream.set_read_timeout(None)?;
    if let Some(broker) = child.texture_source(u32::from_le_bytes(pid)) {
        let source = mellow_surface::direct3d::Imports::from_process(broker);
        if let Err(new) = graphics.set(Mutex::new(source)) {
            *graphics.get().unwrap().lock().unwrap() = new.into_inner().unwrap();
        }
        stream.write_all(b"{\"SharedTextures\":true}\n")?;
    } else {
        stream.write_all(b"{\"SharedTextures\":false}\n")?;
    }
    Ok(())
}

pub(super) enum Mode<'a> {
    Dedicated {
        native: bool,
    },
    Profile {
        capture: bool,
        namespace: Option<&'a str>,
        saved: Option<&'a Saved<'a>>,
        #[cfg(windows)]
        graphics: Option<&'a Graphics>,
    },
}
pub(super) fn token() -> String {
    OsRng
        .sample_iter(Alphanumeric)
        .take(TOKEN_LEN)
        .map(char::from)
        .collect()
}

pub(super) fn connect(
    binary: &Path,
    home: &Path,
    stop: &AtomicBool,
    inspector: bool,
    mode: Mode<'_>,
    files: Option<&super::rules::Files>,
) -> Result<Connection> {
    use std::io::Write;
    let mut command = isolated(binary, home);
    let mut stamp = None;
    let profile = if let Mode::Profile {
        saved: Some(saved), ..
    } = mode
    {
        stamp = saved.configure(&mut command, binary);
        saved.path.to_owned()
    } else {
        let path = home.join("profile");
        fs::create_dir_all(&path)?;
        path
    };
    let prefs = profile.join("user.js");
    match fs::remove_file(&prefs) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let mut prefs = fs::File::create_new(prefs)?;
    prefs.write_all(include_bytes!("../../../../helpers/gecko/prefs.js"))?;
    // 0 is dark and 1 is light. The helper changes this pref later on.
    writeln!(
        prefs,
        "\nuser_pref(\"layout.css.prefers-color-scheme.content-override\", {});",
        u8::from(crate::color_scheme() == crate::ColorScheme::Light)
    )?;
    let token = token();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    if let Some(files) = files {
        files.configure(&mut command);
    }
    let (version, native) = match mode {
        Mode::Dedicated { native } => ("v1", native),
        Mode::Profile {
            namespace, capture, ..
        } => {
            #[cfg(target_os = "linux")]
            super::audio::configure(&mut command, true);
            if capture {
                command.env("MELLOW_MEDIA", "1");
            }
            if let Some(key) = namespace {
                command.env("MELLOW_WINDOW_KEY", key);
            }
            ("v4", namespace.is_some())
        }
    };
    #[cfg(windows)]
    let graphics = match mode {
        Mode::Profile { graphics, .. }
            if !native
                && compositor_requested()
                && (crate::acceleration::shared()
                    || std::env::var("MELLOW_GECKO_D3D11").as_deref() == Ok("1")) =>
        {
            graphics.filter(|_| super::texture_probe::available())
        }
        _ => None,
    };
    #[cfg(windows)]
    let version = if graphics.is_some() {
        command.env("MELLOW_HEADLESS_D3D11", "1");
        "v5"
    } else {
        version
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("MOZ_CRASHREPORTER_DISABLE", "1")
        .env("MELLOW_HOST_HOME", home)
        .env("MELLOW_SURFACE", format!("{version}:{port}:{token}"))
        .arg("--no-remote");
    if inspector {
        command.env("MELLOW_INSPECTABLE", "1");
    }
    if native {
        ensure!(
            cfg!(target_os = "linux"),
            "Gecko on Wayland is available only on Linux."
        );
        command
            .env("MOZ_ENABLE_WAYLAND", "1")
            .env("XDG_SESSION_TYPE", "wayland")
            .env("GDK_BACKEND", "wayland")
            .env("NO_AT_BRIDGE", "1")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .env("MELLOW_WAYLAND", "1");
    } else {
        // The shell owns the display. A kiosk fullscreen transition on a
        // secondary headless widget can freeze its refresh driver after the
        // first transaction. Let Gecko transition the DOM without resizing
        // the synthetic monitor or waiting for a native window notification.
        prefs.write_all(b"\nuser_pref(\"full-screen-api.ignore-widgets\", true);\n")?;
        command.arg("--headless").env("MOZ_HEADLESS", "1");
        if compositor_requested() {
            command.env("MELLOW_HEADLESS_COMPOSITOR", "1");
        } else if cfg!(target_os = "macos")
            || std::env::var("MELLOW_GECKO_SNAPSHOT").as_deref() == Ok("1")
        {
            // Ask each page to paint itself again for every frame. Slower,
            // but the only path we have tested on a Mac.
            command.env("MELLOW_HEADLESS_SNAPSHOT", "1");
        }
    }
    #[cfg(target_os = "windows")]
    command.arg("--wait-for-browser");
    if cfg!(debug_assertions) && std::env::var_os("MELLOW_GECKO_LOG").is_some() {
        command.stderr(Stdio::inherit()).stdout(Stdio::inherit());
        prefs.write_all(b"\nuser_pref(\"browser.dom.window.dump.enabled\",true);\n")?;
    }
    prefs.flush()?;
    command
        .arg("--profile")
        .arg(profile)
        .args(["--kiosk", "about:blank"]);
    let mut child = Process::spawn(&mut command)?;
    let deadline = Instant::now() + LIMIT;
    while !stop.load(Ordering::Acquire) {
        ensure!(Instant::now() < deadline, "Gecko took too long to start.");
        if let Some(status) = child.try_wait()? {
            bail!("Gecko stopped ({status}).")
        }
        match listener.accept() {
            Ok((mut stream, from)) => {
                if !from.ip().is_loopback() || !authenticate(&mut stream, &token).unwrap_or(false) {
                    continue;
                }
                drop(listener);
                stream.set_nodelay(true)?;
                stream.set_write_timeout(Some(Duration::from_secs(5)))?;
                #[cfg(windows)]
                if let Some(graphics) = graphics {
                    negotiate_textures(&child, &mut stream, graphics)?;
                }
                // Record the bundle only after Gecko loaded the helper. A
                // missing or incomplete comment just forces a fresh load.
                if let Some(stamp) = stamp {
                    let _ = prefs.write_all(stamp.as_bytes());
                }
                return Ok(Connection {
                    child,
                    input: Box::new(stream.try_clone()?),
                    output: Box::new(stream),
                });
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(8))
            }
            Err(err) => return Err(err.into()),
        }
    }
    bail!("Gecko startup cancelled.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn renderer_can_pause_after_authenticating_on_a_nonblocking_listener() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let credential = "h".repeat(TOKEN_LEN);
        let mut writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        // On macOS connect can finish before the listener reports readiness.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut reader = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("accept: {e}"),
            }
        };
        // Winsock inherits this property from the listener. Exercise it on all hosts.
        reader.set_nonblocking(true).unwrap();
        writer.write_all(credential.as_bytes()).unwrap();
        assert!(authenticate(&mut reader, &credential).unwrap());
        let next = thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            writer.write_all(b"MLE1").unwrap();
        });
        let mut header = [0; 4];
        reader.read_exact(&mut header).unwrap();
        next.join().unwrap();
        assert_eq!(&header, b"MLE1");
    }

    #[test]
    fn accept_only_a_complete_matching_handshake() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let credential = "k".repeat(TOKEN_LEN);
        for (request, expected) in [
            ("GET / HTTP/1.1\r\n\r\n".to_string(), false),
            ("k".repeat(TOKEN_LEN - 1), false),
            ("a".repeat(TOKEN_LEN), false),
            (format!("{credential}MLE1"), true),
        ] {
            let mut writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            writer.write_all(request.as_bytes()).unwrap();
            drop(writer);
            let mut reader = listener.accept().unwrap().0;
            assert_eq!(authenticate(&mut reader, &credential).unwrap(), expected);
            if expected {
                let mut next = [0; 4];
                reader.read_exact(&mut next).unwrap();
                assert_eq!(&next, b"MLE1");
            }
        }
    }
}
