//! Print an opt-in systemd user unit. Rendering a unit must never start a
//! listener, upgrade the database, touch existing units, or read a setup code.
use anyhow::{Context, Result, ensure};
use mellow_relay::installation::{directory, private_file};
use mellow_wire::link::Transport;
use std::{
    env,
    io::Read,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Keep the installer's stable symlink. current_exe() resolves it to a
/// versioned directory that a future update must be able to replace.
fn launcher() -> Result<PathBuf> {
    let own = env::current_exe()?;
    let arg = PathBuf::from(env::args_os().next().context("Missing relay executable.")?);
    let path = if arg.components().count() > 1 {
        arg
    } else {
        env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join(&arg))
            .find(|path| path.canonicalize().is_ok_and(|bin| bin == own))
            .context("Run the command with the full path to mellow-relay.")?
    };
    let path = std::path::absolute(path)?;
    ensure!(
        path.canonicalize()? == own,
        "The relay executable changed. Run the command again."
    );
    Ok(path)
}

// systemd.syntax uses C-style quoting. ExecStart's ':' prefix disables
// environment variable expansion but leaves specifiers active.
fn quote(path: &Path) -> Result<String> {
    let text = path.to_str().context("Use UTF-8 paths in the unit file.")?;
    ensure!(
        path.is_absolute() && !text.chars().any(char::is_control),
        "Use absolute paths without control characters in the unit file."
    );
    Ok(text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%"))
}

fn render(program: &Path, home: &Path, bind: Option<&str>, daily: Option<&Path>) -> Result<String> {
    directory(home)?;
    private_file(&home.join("relay.sqlite"))?;
    let mut endpoint = String::new();
    private_file(&home.join("endpoint"))?
        .take(386)
        .read_to_string(&mut endpoint)?;
    let address = endpoint.strip_suffix('\n').unwrap_or(&endpoint);
    let state = quote(&home.canonicalize()?)?;
    let key = home.join("relay.key");
    let start = match Transport::parse(address).context("Check the saved relay address.")? {
        Transport::Direct(_) => {
            ensure!(
                private_file(&key)?.metadata()?.len() == 32,
                "Invalid relay identity."
            );
            let listen = bind
                .and_then(|s| s.parse::<SocketAddr>().ok())
                .filter(|s| s.port() != 0)
                .context("Specify the IP address and port for the direct TLS listener.")?;
            let listen = listen.to_string().replace('%', "%%");
            format!(
                r#"ExecStart=:/usr/bin/env "{}" serve-direct "{state}" {listen}"#,
                quote(program)?
            )
        }
        Transport::Proxy => {
            ensure!(
                bind.is_none() && !key.try_exists()? && !key.is_symlink(),
                "The Tailscale service uses the saved endpoint. Omit the listener address."
            );
            ensure!(
                address
                    .strip_prefix("wss://")
                    .and_then(|host| host.split_once(':'))
                    .is_some_and(|(host, _)| host.ends_with(".ts.net")),
                "Use a Tailscale relay directory."
            );
            let launcher = program.with_file_name("mellow-sync");
            let meta = launcher
                .metadata()
                .context("Keep mellow-sync next to mellow-relay.")?;
            ensure!(
                meta.is_file() && meta.permissions().mode() & 0o111 != 0,
                "Make mellow-sync executable."
            );
            format!(
                r#"Environment="MELLOW_RELAY_HOME={state}"
ExecStart=:/usr/bin/env "{}" serve --tailscale"#,
                quote(&launcher)?
            )
        }
    };
    let backups = match daily {
        Some(folder) => {
            directory(folder)?;
            format!(r#" --daily-backups "{}""#, quote(folder)?)
        }
        None => String::new(),
    };
    Ok(format!(
        "[Unit]
Description=Mellow Next personal relay

[Service]
Type=exec
{start}{backups}
UMask=0077
NoNewPrivileges=yes
LimitCORE=0
KillMode=mixed
TimeoutStopSec=30s
Restart=always
RestartSec=10s

[Install]
WantedBy=default.target"
    ))
}

pub(super) fn print(home: &Path, listen: Option<&str>, daily: Option<&Path>) -> Result<()> {
    println!("{}", render(&launcher()?, home, listen, daily)?);
    Ok(())
}
