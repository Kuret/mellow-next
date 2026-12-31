//! Talk only to the loopback port announced by the new Ladybird child.
//! No address, driver command, profile or port comes from page content.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(12);

// Keep only known protocol error codes. A WebDriver message or stack trace
// can contain arbitrary page text, input or an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    Timeout,
    WindowClosed,
    Action,
    Other,
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WebDriver {self:?}")
    }
}

impl std::error::Error for Rejected {}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn program() -> Result<PathBuf> {
    let path = match env::var_os("MELLOW_LADYBIRD_DRIVER") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()?
            .with_file_name(format!("ladybird-driver{}", env::consts::EXE_SUFFIX)),
    };
    ensure!(path.is_absolute() && path.is_file());
    Ok(path)
}

fn port(line: &str) -> Result<u16> {
    let port = line
        .trim_end()
        .strip_prefix("Listening on 127.0.0.1:")
        .context("driver")?
        .parse()?;
    ensure!(port != 0);
    Ok(port)
}

fn start() -> Result<(Server, u16)> {
    let home = PathBuf::from(env::var_os("HOME").context("home")?);
    ensure!(home.is_absolute() && env::current_dir()?.canonicalize()? == home.canonicalize()?);
    ensure!(env::var_os("TMPDIR").as_deref() == Some(home.as_os_str()));
    #[cfg(windows)]
    for name in ["TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
        ensure!(env::var_os(name).as_deref() == Some(home.as_os_str()));
    }
    let mut command = Command::new(program()?);
    let mut profiles = std::ffi::OsString::from("--profiles-directory=");
    profiles.push(home);
    command
        .args(["--headless", "--listen-address=127.0.0.1", "--port=0"])
        .arg(profiles)
        .env_remove("MELLOW_MODE")
        .env_remove("MELLOW_LADYBIRD_DRIVER")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(all(feature = "fixture-log", debug_assertions))]
    command.stderr(Stdio::inherit());
    // Both processes inherit this preview's private working directory.
    // Ladybird adds /webdriver/session_<pid>_<uuid> to its runtime path,
    // which otherwise exceeds sockaddr_un.sun_path in normal Windows TEMP
    // directories. The profile path and TMP stay absolute.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW. The driver stays in the renderer's job.
        command
            .env("TEMP", ".")
            .arg("--force-cpu-painting")
            .creation_flags(0x0800_0000);
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::process;
        use std::os::unix::process::CommandExt;
        command
            .env("XDG_RUNTIME_DIR", "/proc/self/cwd")
            .env("QT_QPA_PLATFORM", "offscreen");
        let parent = process::getpid();
        // SAFETY: Only direct, allocation-free syscalls run after fork.
        unsafe {
            command.pre_exec(move || {
                process::set_parent_process_death_signal(Some(process::Signal::KILL))?;
                if process::getppid() != Some(parent) {
                    return Err(io::Error::from_raw_os_error(
                        rustix::io::Errno::SRCH.raw_os_error(),
                    ));
                }
                Ok(())
            });
        }
    }
    let mut server = Server(command.spawn()?);
    let mut output = BufReader::new(server.0.stdout.take().context("pipe")?);
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut line = String::new();
        if (&mut output).take(128).read_line(&mut line).is_ok() && line.ends_with('\n') {
            let _ = tx.send(port(&line));
        }
        drop(tx);
        let _ = io::copy(&mut output, &mut io::sink());
    });
    let number = rx.recv_timeout(TIMEOUT)??;
    Ok((server, number))
}

// The shipped driver sends a Content-Length on both success and failure.
// Do not redirect, consult proxy variables, or accept an unbounded allocation.
fn response(reader: &mut impl BufRead, limit: usize) -> Result<Value> {
    let mut headers = (&mut *reader).take(8192);
    let mut line = String::new();
    headers.read_line(&mut line)?;
    let ok = line == "HTTP/1.1 200 OK\r\n";
    if !ok {
        let code = line
            .strip_prefix("HTTP/1.1 ")
            .and_then(|s| s.split_once(' '))
            .context("status")?
            .0;
        ensure!(code.len() == 3 && (400..600).contains(&code.parse::<u16>()?));
    }
    let mut length = None;
    loop {
        line.clear();
        headers.read_line(&mut line)?;
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').context("header")?;
        ensure!(!key.eq_ignore_ascii_case("transfer-encoding"));
        if key.eq_ignore_ascii_case("content-length") {
            ensure!(length.is_none());
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let count = length.context("length")?;
    ensure!(count <= limit);
    let mut bytes = vec![0; count];
    reader.read_exact(&mut bytes)?;
    let mut reply: Value = serde_json::from_slice(&bytes)?;
    let value = reply.get_mut("value").context("value")?.take();
    if !ok {
        return Err(match value["error"].as_str().context("driver error")? {
            "timeout" => Rejected::Timeout,
            "no such window" => Rejected::WindowClosed,
            "move target out of bounds" | "element not interactable" | "unexpected alert open" => {
                Rejected::Action
            }
            _ => Rejected::Other,
        }
        .into());
    }
    Ok(value)
}

pub struct Driver {
    pipe: BufReader<TcpStream>,
    port: u16,
    path: String,
    window: String,
    _server: Server,
}

impl Driver {
    pub fn open() -> Result<Self> {
        let (server, port) = start().context("driver startup")?;
        let socket = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&socket, TIMEOUT).context("driver connection")?;
        // The driver gives the browser 30 seconds to open its first window.
        // Only the initial session request can outlast the normal deadline.
        stream.set_read_timeout(Some(Duration::from_secs(33)))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        stream.set_nodelay(true)?;
        let mut driver = Self {
            pipe: BufReader::new(stream),
            port,
            path: "/session".into(),
            window: String::new(),
            _server: server,
        };
        let session = driver.post(
            "",
            json!({"capabilities":{"alwaysMatch":{
                "pageLoadStrategy":"eager","unhandledPromptBehavior":"dismiss",
                "timeouts":{"pageLoad":2500,"script":3000,"implicit":0}
            }}}),
        )?;
        driver.pipe.get_mut().set_read_timeout(Some(TIMEOUT))?;
        ensure!(session["capabilities"]["browserName"] == "ladybird");
        let id = session["sessionId"].as_str().context("session")?;
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        );
        driver.path.push('/');
        driver.path.push_str(id);
        driver.window = driver
            .get("/window")?
            .as_str()
            .context("window")?
            .to_owned();
        ensure!(!driver.window.is_empty());
        Ok(driver)
    }

    fn send(&mut self, method: &str, action: &str, data: &[u8]) -> Result<Value> {
        let stream = self.pipe.get_mut();
        write!(
            stream,
            "{method} {}{action} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n",
            self.path,
            self.port,
            data.len()
        )?;
        stream.write_all(data)?;
        let limit = if action == "/screenshot" {
            64 << 20
        } else {
            1 << 20
        };
        // Only the operation name is safe to log. Keep session IDs, payloads
        // and response bodies private even when the driver reports an error.
        response(&mut self.pipe, limit).with_context(|| format!("{method} /session{action}"))
    }

    pub fn get(&mut self, action: &str) -> Result<Value> {
        self.send("GET", action, &[])
    }
    pub fn post(&mut self, action: &str, data: Value) -> Result<Value> {
        self.send("POST", action, &serde_json::to_vec(&data)?)
    }
    pub fn release(&mut self) -> Result<()> {
        self.send("DELETE", "/actions", &[])?;
        Ok(())
    }

    /// Only the window created with the session may send or receive input.
    /// Close popups and reselect that original window before taking a frame.
    pub fn close_popups(&mut self) -> Result<bool> {
        let handles = self.get("/window/handles")?;
        let handles = handles.as_array().context("windows")?;
        ensure!(handles.iter().any(|h| h == &self.window) && handles.len() <= 8);
        if handles.len() == 1 {
            return Ok(false);
        }
        for handle in handles {
            let handle = handle.as_str().context("window")?;
            if handle == self.window {
                continue;
            }
            let closed = self
                .post("/window", json!({"handle":handle}))
                .and_then(|_| self.send("DELETE", "/window", &[]));
            if let Err(error) = closed
                && error.downcast_ref::<Rejected>() != Some(&Rejected::WindowClosed)
            {
                return Err(error);
            }
        }
        self.post("/window", json!({"handle":self.window}))?;
        Ok(true)
    }
    pub fn close(mut self) {
        let _ = self
            .pipe
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(1)));
        let _ = self.send("DELETE", "", &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_loopback_announcement_selects_a_port() {
        assert_eq!(port("Listening on 127.0.0.1:57321\r\n").unwrap(), 57321);
        for bad in [
            "127.0.0.1:80",
            "Listening on 0.0.0.0:80",
            "Listening on 127.0.0.1:0",
            "Listening on 127.0.0.1:65536",
        ] {
            assert!(port(bad).is_err());
        }
    }
    #[test]
    fn a_rejected_command_leaves_the_next_response_readable() {
        let body = r#"{"value":{"error":"timeout","message":"private page text"}}"#;
        let replies = format!(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\n\r\n{body}HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{{\"value\":2}}",
            body.len()
        );
        let mut stream = replies.as_bytes();
        let error = response(&mut stream, 200).unwrap_err();
        assert_eq!(error.downcast_ref::<Rejected>(), Some(&Rejected::Timeout));
        assert!(!format!("{error:#}").contains("private"));
        assert_eq!(response(&mut stream, 11).unwrap(), json!(2));
    }

    #[test]
    fn read_one_bounded_response_at_a_time() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"value\":2}";
        let replies = ok.repeat(2);
        let mut stream = replies.as_bytes();
        assert_eq!(response(&mut stream, 11).unwrap(), json!(2));
        assert_eq!(response(&mut stream, 11).unwrap(), json!(2));
        assert!(stream.is_empty());
        for body in [
            "",
            "HTTP/1.1 302 Found\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nContent-Length: 1\r\n\r\n{\"value\":2}",
            "HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{}",
            ok,
        ] {
            assert!(response(&mut body.as_bytes(), 10).is_err());
        }
    }
}
