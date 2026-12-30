#[cfg(target_os = "linux")]
mod daily;
#[cfg(target_os = "linux")]
mod service;
mod setup;
#[cfg(target_os = "linux")]
mod setup_qr;
#[cfg(target_os = "linux")]
mod standalone;

use anyhow::{Result, bail, ensure};
use axum::serve::ListenerExt;
use mellow_relay::{Log, router};
use mellow_wire::link::Transport;
use std::{env, net::SocketAddr, path::Path};
use tokio::net::TcpListener;

fn proxy_relay(path: &Path) -> Result<Log> {
    let log = Log::open(path)?;
    ensure!(
        log.transport()? == Transport::Proxy,
        "This relay requires direct TLS."
    );
    Ok(log)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--version"] {
        println!("mellow-relay {}", mellow_version::LABEL);
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let (args, daily) = daily::options(&args)?;
    #[cfg(not(target_os = "linux"))]
    let args = args.as_slice();
    #[cfg(all(unix, not(target_os = "linux")))]
    let daily = None;
    match args {
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "list-backups" => {
            ensure!(
                !dir.chars().any(char::is_control),
                "Use a daily backup directory without control characters."
            );
            for copy in Log::list_daily_backups(Path::new(dir))? {
                println!("{}", copy.display());
            }
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, rest @ ..] if cmd == "service-unit" && rest.len() <= 1 => {
            service::print(Path::new(dir), rest.first().map(String::as_str), daily)?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "finish-direct" => standalone::finish(Path::new(dir))?,
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "qr" => setup_qr::show(Path::new(dir)).await?,
        #[cfg(target_os = "linux")]
        [cmd, dir, host] if cmd == "init-direct" => standalone::init(Path::new(dir), host)?,
        #[cfg(target_os = "linux")]
        [cmd, dir] if cmd == "reissue-direct" => standalone::reissue(Path::new(dir))?,
        #[cfg(target_os = "linux")]
        [cmd, dir, rest @ ..] if cmd == "renew-direct" && rest.len() <= 1 => {
            standalone::replace(Path::new(dir), rest.first().map(String::as_str)).await?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, rest @ ..] if cmd == "server-code" && rest.len() <= 1 => {
            standalone::code(Path::new(dir), rest.first().map(String::as_str))?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, rest @ ..] if cmd == "server-qr" && rest.len() <= 1 => {
            setup_qr::server(Path::new(dir), rest.first().map(String::as_str)).await?;
        }
        #[cfg(target_os = "linux")]
        [cmd, dir, rest @ ..] if cmd == "serve-direct" && rest.len() <= 1 => {
            standalone::serve(Path::new(dir), rest.first().map(String::as_str), daily).await?;
        }
        [cmd] if matches!(cmd.as_str(), "help" | "--help" | "-h") => {
            println!(
                "mellow-relay init DB ENDPOINT CODE_FILE\nmellow-relay reissue DB ENDPOINT CODE_FILE\nmellow-relay serve DB ADDRESS"
            );
            #[cfg(target_os = "linux")]
            println!(
                "mellow-relay init-direct DIRECTORY HOST[:PORT]\nmellow-relay reissue-direct DIRECTORY\nmellow-relay finish-direct DIRECTORY\nmellow-relay renew-direct DIRECTORY [HOST[:PORT]]\nmellow-relay server-qr DIRECTORY [PREVIOUS_SERVER_ID]\nmellow-relay server-code DIRECTORY [PREVIOUS_SERVER_ID]\nmellow-relay serve-direct DIRECTORY [BIND_IP:PORT]\nmellow-relay qr DIRECTORY\nmellow-relay service-unit DIRECTORY [BIND_IP:PORT]\nmellow-relay list-backups DIRECTORY\nFor serve, serve-direct or service-unit, add --daily-backups DIRECTORY to keep seven verified copies."
            );
            println!(
                "mellow-relay devices DB\nmellow-relay revoke DB DEVICE\nmellow-relay backup DB DESTINATION\nmellow-relay verify BACKUP"
            );
        }
        [cmd, db, endpoint, output] if matches!(cmd.as_str(), "init" | "reissue") => {
            ensure!(
                Transport::parse(endpoint) == Some(Transport::Proxy),
                "Use a private relay address."
            );
            setup::write_code(Path::new(db), endpoint, Path::new(output), cmd == "reissue")?;
            println!(
                "The setup code is in the file you chose. Use it within one hour, then delete the file."
            );
        }
        #[cfg(unix)]
        [cmd, db, address] if cmd == "serve" && address.starts_with("unix:") => {
            serve_socket(Path::new(db), Path::new(&address[5..]), daily).await?;
        }
        [cmd, db, address] if cmd == "serve" => {
            let address: SocketAddr = address.parse()?;
            ensure!(
                address.ip().is_loopback(),
                "Bind the relay to loopback behind a private TLS proxy."
            );
            let log = proxy_relay(Path::new(db))?;
            let listener = TcpListener::bind(address).await?;
            #[cfg(target_os = "linux")]
            daily::watch(&log, Path::new(db), daily);
            println!("Mellow relay listening on {}", listener.local_addr()?);
            let listener = listener.tap_io(|tcp| {
                let _ = tcp.set_nodelay(true);
            });
            axum::serve(listener, router(log)).await?;
        }
        [cmd, db] if cmd == "devices" => {
            let entries = Log::open(Path::new(db))?.devices()?;
            println!("{:<36}  {:<7}  APPROVED BY", "DEVICE", "ACCESS");
            for entry in entries {
                let issuer = entry
                    .issuer
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "Setup".into());
                let access = if entry.revoked {
                    "Revoked"
                } else if entry.recovery {
                    "Recovery"
                } else {
                    "Active"
                };
                println!("{}  {access:<7}  {issuer}", entry.device);
            }
        }
        [cmd, db, device] if cmd == "revoke" => {
            Log::open(Path::new(db))?.revoke(device.parse()?)?
        }
        [cmd, db, path] if cmd == "backup" => Log::open(Path::new(db))?.backup(Path::new(path))?,
        [cmd, path] if cmd == "verify" => {
            let info = Log::verify_backup(Path::new(path))?;
            println!(
                "Verified relay backup for {}. Streams: {}. Entries: {}.",
                info.server, info.streams, info.entries
            );
        }
        _ => bail!("Run mellow-relay --help for available commands."),
    }
    Ok(())
}
#[cfg(unix)]
async fn serve_socket(db: &Path, path: &Path, _daily: Option<&Path>) -> Result<()> {
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    use tokio::net::UnixListener;
    let Some(parent) = path
        .parent()
        .filter(|_| path.is_absolute() && path.file_name().is_some())
    else {
        bail!("Use an absolute socket path in a private directory.");
    };
    let dir = fs::symlink_metadata(parent)?;
    ensure!(
        dir.is_dir() && dir.mode() & 0o077 == 0 && dir.uid() == fs::metadata(db)?.uid(),
        "Choose a private socket directory owned by the relay user."
    );
    // Never unlink an existing socket, even when it looks stale. Each
    // foreground proxy gets a fresh directory that it cleans up on exit.
    let socket = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let log = proxy_relay(db)?;
    #[cfg(target_os = "linux")]
    daily::watch(&log, db, _daily);
    println!("Mellow relay listening on a private socket.");
    axum::serve(socket, router(log)).await?;
    Ok(())
}
