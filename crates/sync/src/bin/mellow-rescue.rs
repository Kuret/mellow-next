//! Offline Linux client. No listener, HTTP client, WebSocket, or secret
//! command-line parameters. The destination directory must not exist.
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use mellow_sync::restore::{PasswordRequest, SpaceKeys};
    use mellow_wire::link::{LinkCode, Transport};
    use std::{env, path::Path};
    use zeroize::Zeroizing;

    const HELP: &str = "Usage: mellow-rescue BACKUP --check\n       mellow-rescue BACKUP NEW_DIRECTORY wss://host:port/v1/live\n       mellow-rescue BACKUP NEW_DIRECTORY --direct HOST[:PORT]";
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{HELP}");
        println!(
            "Keep recovery-code.txt on this computer. Copy only the relay directory to the new host."
        );
        return Ok(());
    }
    let read_code = || rpassword::prompt_password("Recovery code: ").map(Zeroizing::new);
    let password = |space| {
        let prompt = format!("Password for Space {space}: ");
        Ok(Zeroizing::new(rpassword::prompt_password(prompt)?))
    };
    if let [input, flag] = args.as_slice()
        && flag == "--check"
    {
        let input = Path::new(input);
        ensure!(input.is_file(), "Choose a standalone backup file.");
        let report = SpaceKeys::default().verify(input, &read_code()?, password)?;
        println!(
            "Verified {} edits in {} streams.",
            report.entries, report.streams
        );
        return Ok(());
    }
    let (input, output, address, direct) = match args.as_slice() {
        [input, output, endpoint] => (input, output, endpoint, false),
        [input, output, flag, host] if flag == "--direct" => (input, output, host, true),
        _ => anyhow::bail!(HELP),
    };
    let endpoint = address.to_str().context("Enter a relay address.")?;
    if !direct {
        ensure!(
            LinkCode::supports(endpoint)
                && endpoint.starts_with("wss://")
                && Transport::parse(endpoint) == Some(Transport::Proxy),
            "Use a secure relay address ending in /v1/live or choose --direct."
        );
    }
    let input = Path::new(input);
    let output = Path::new(output);
    ensure!(input.is_file(), "Choose a standalone backup file.");
    ensure!(
        !output.try_exists()?,
        "Choose a directory that does not exist."
    );
    if direct {
        eprintln!("Restoring offline with a new TLS identity.");
    } else {
        eprintln!("Restoring offline for {endpoint}");
    }
    let recovery = read_code()?;
    let request = |req| match req {
        PasswordRequest::Existing(id) => password(id),
        PasswordRequest::New(number) => {
            let first = Zeroizing::new(rpassword::prompt_password(format!(
                "New password for Protected Space {number}: "
            ))?);
            let second = Zeroizing::new(rpassword::prompt_password("Confirm the new password: ")?);
            ensure!(first == second, "The passwords don’t match.");
            Ok(first)
        }
    };
    let report = if direct {
        SpaceKeys::default().restore_direct(input, output, endpoint, &recovery, request)?
    } else {
        SpaceKeys::default().restore(input, output, endpoint, &recovery, request)?
    };
    println!(
        "Verified {} edits in {} streams.",
        report.entries, report.streams
    );
    println!("Copy only the relay directory to the new host.");
    println!("Keep recovery-code.txt private. Use it once to link a fresh browser.");
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("Run mellow-rescue on Linux.")
}
