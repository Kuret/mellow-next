//! Interactive setup only. Do not send an enrollment secret to a pipe,
//! the service's normal output, a URL, a QR service or a temporary image.
use anyhow::{Context, Result, bail, ensure};
use mellow_relay::{
    Log,
    installation::{DirectRelay, directory, private_file},
};
use mellow_wire::link::{LinkCode, MAX_CODE, Transport};
use qrcode::{Color, QrCode};
use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    time::Duration,
};
use tokio::signal::unix::{SignalKind, signal};
use zeroize::Zeroizing;

const QUIET: usize = 4;
const LIGHT: char = ' ';

fn active(dir: &Path) -> Result<(Log, LinkCode)> {
    directory(dir)?;
    let mut address = String::new();
    private_file(&dir.join("endpoint"))?
        .take(386)
        .read_to_string(&mut address)?;
    let db = dir.join("relay.sqlite");
    private_file(&db)?;
    let log = Log::open(&db)?;
    ensure!(log.is_personal(), "Use a personal relay.");
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name != "setup-code.txt" && !(name.starts_with("setup-code-") && name.ends_with(".txt"))
        {
            continue;
        }
        let mut raw = Zeroizing::new(String::new());
        private_file(&entry.path())?
            .take((MAX_CODE + 1) as u64)
            .read_to_string(&mut raw)?;
        if let Some(code) = LinkCode::parse(&raw)
            && code.transfer_key().is_none()
            && code.endpoint == address.trim_end()
            && code.stream.server == log.server
            && code.transport() == log.transport()?
            && log.recognizes_link(&code.ticket().permit)?
        {
            return Ok((log, code));
        }
    }
    bail!(
        "No active setup code. Reissue it before linking your first device, or link from a device you already use."
    )
}

fn draw(qr: &QrCode) -> Zeroizing<String> {
    let width = qr.width() + QUIET * 2;
    let dark = |x: usize, y: usize| {
        let inner = QUIET..width - QUIET;
        inner.contains(&x) && inner.contains(&y) && qr[(x - QUIET, y - QUIET)] == Color::Dark
    };
    let mut output = Zeroizing::new(String::with_capacity(width * width * 2 + width * 16));
    for y in (0..width).step_by(2) {
        output.push_str("\x1b[30;107m");
        for x in 0..width {
            output.push(match (dark(x, y), dark(x, y + 1)) {
                (false, false) => LIGHT,
                (false, true) => '▄',
                (true, false) => '▀',
                (true, true) => '█',
            });
        }
        output.push_str("\x1b[0m\r\n");
    }
    output
}

struct Screen;

impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[0m\x1b[2J\x1b[H\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
    }
}

fn terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Open a private interactive terminal to show the QR code."
    );
    Ok(())
}

pub(super) async fn show(dir: &Path) -> Result<()> {
    terminal()?;
    let (log, code) = active(dir)?;
    let label = Transport::direct_label(&code.endpoint).unwrap_or_else(|| code.endpoint.clone());
    display(&label, code.encode().as_bytes(), || {
        log.recognizes_link(&code.ticket().permit)
    })
    .await
}

pub(super) async fn server(dir: &Path, previous: Option<&str>) -> Result<()> {
    terminal()?;
    let relay = DirectRelay::open(dir)?;
    let change = relay.log.server_change(&relay.endpoint, previous)?;
    let label = super::standalone::labels(&relay, &change)?;
    display(&label, change.encode().as_bytes(), || {
        Ok(relay.log.transport()? == Transport::Direct(relay.identity.fingerprint()))
    })
    .await
}

async fn display(label: &str, data: &[u8], valid: impl Fn() -> Result<bool>) -> Result<()> {
    let qr = QrCode::new(data).context("Could not create the QR code.")?;
    let size = rustix::termios::tcgetwinsize(io::stdout())?;
    let width = qr.width() + 2 * QUIET;
    let cols = width + 1;
    let rows = width.div_ceil(2)
        + 2
        + label
            .lines()
            .map(|l| l.len().div_ceil(width))
            .sum::<usize>();
    ensure!(
        usize::from(size.ws_col) >= cols && usize::from(size.ws_row) >= rows,
        "Enlarge the terminal to at least {cols} columns and {rows} rows, or paste the code."
    );
    let mut stop = signal(SignalKind::terminate())?;
    let mut cancel = signal(SignalKind::interrupt())?;
    let mut resize = signal(SignalKind::window_change())?;
    let (send, mut enter) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0u8; 1]);
        let _ = send.send(());
    });
    let _screen = Screen;
    {
        let mut out = io::stdout().lock();
        write!(
            out,
            "\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H{label}\r\n{}",
            draw(&qr).as_str()
        )?;
        writeln!(
            out,
            "Scan this code in Mellow Next. Press Enter to hide it."
        )?;
        out.flush()?;
    }
    let expires = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(expires);
    loop {
        tokio::select! {
            _ = &mut enter => break,
            _ = stop.recv() => break,
            _ = cancel.recv() => break,
            _ = resize.recv() => break,
            _ = &mut expires => break,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                if !valid()? { break; }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_current_setup_file_can_be_displayed() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let dir = parent.path().join("relay");
        super::super::standalone::init(&dir, "sync.example")?;
        let (_, start) = active(&dir)?;
        let renewed = dir.join("setup-code-next.txt");
        super::super::setup::write_code(
            &dir.join("relay.sqlite"),
            &start.endpoint,
            &renewed,
            true,
        )?;
        let (_, valid) = active(&dir)?;
        assert!(start.ticket() != valid.ticket());
        fs::remove_file(renewed)?;
        assert!(active(&dir).is_err());
        Ok(())
    }
}
