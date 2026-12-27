mod setup;

use anyhow::{Result, bail, ensure};
use axum::serve::ListenerExt;
use mellow_relay::{Log, router};
use std::{env, net::SocketAddr, path::Path};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, db, endpoint, output] if matches!(cmd.as_str(), "init" | "reissue") => {
            setup::write_code(Path::new(db), endpoint, Path::new(output), cmd == "reissue")?;
            println!(
                "The setup code is in the file you chose. Use it within one hour, then delete the file."
            );
        }
        [cmd, db, address] if cmd == "serve" => {
            let address: SocketAddr = address.parse()?;
            ensure!(
                address.ip().is_loopback(),
                "Bind the relay to loopback behind a private TLS proxy."
            );
            let log = Log::open(Path::new(db))?;
            let listener = TcpListener::bind(address).await?;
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
        _ => bail!(
            "Use mellow-relay init DB ENDPOINT CODE_FILE, reissue DB ENDPOINT CODE_FILE, serve DB IP:PORT, devices DB, revoke DB DEVICE, backup DB DESTINATION or verify BACKUP."
        ),
    }
    Ok(())
}
