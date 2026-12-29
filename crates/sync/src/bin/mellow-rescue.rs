//! Offline Linux client. No listener, HTTP client, WebSocket, or secret
//! command-line parameters. The destination directory must not exist.
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use mellow_sync::restore::{PasswordRequest, SpaceKeys, SpaceLabel, save_space_key};
    use mellow_wire::link::{LinkCode, Transport};
    use std::{env, path::Path};
    use zeroize::Zeroizing;

    const HELP: &str = "Usage: mellow-rescue BACKUP --check [--space-key FILE ...]
       mellow-rescue BACKUP --save-space-key NUMBER NEW_FILE
       mellow-rescue BACKUP NEW_DIRECTORY wss://host:port/v1/live [--space-key FILE ...]
       mellow-rescue BACKUP NEW_DIRECTORY --direct HOST[:PORT] [--space-key FILE ...]

Use the number in the browser’s Protected Space label. Repeat --space-key for each file.
Store each key file offline, separately from your backup and recovery code.";
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!("{HELP}");
        println!(
            "Keep recovery-code.txt on this computer. Copy only the relay directory to the new host."
        );
        return Ok(());
    }
    let read_code = || rpassword::prompt_password("Recovery code: ").map(Zeroizing::new);
    let password = |space: SpaceLabel| {
        let prompt = format!("Password for Protected Space {}: ", space.number);
        Ok(Zeroizing::new(rpassword::prompt_password(prompt)?))
    };
    let (input, rest) = args.split_first().context(HELP)?;
    let input = Path::new(input);
    ensure!(input.is_file(), "Choose a standalone backup file.");
    if let [flag, number, file] = rest
        && flag == "--save-space-key"
    {
        let number = number
            .to_str()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .context("Enter the Protected Space number.")?;
        let path = Path::new(file);
        ensure!(!path.try_exists()?, "Choose a new file for the Space key.");
        eprintln!(
            "This key file can recover Protected Space {number} from backups of that Space on the same relay. You can’t revoke copies."
        );
        save_space_key(input, &read_code()?, number, path, password)?;
        println!(
            "Space key saved. Keep it offline, separately from your backup and recovery code."
        );
        return Ok(());
    }

    let mut keys = SpaceKeys::default();
    let at = rest
        .iter()
        .position(|arg| arg == "--space-key")
        .unwrap_or(rest.len());
    let (command, files) = rest.split_at(at);
    for pair in files.chunks(2) {
        let [flag, path] = pair else {
            anyhow::bail!(HELP)
        };
        ensure!(flag == "--space-key", HELP);
        keys.add(Path::new(path))?;
    }
    if let [flag] = command
        && flag == "--check"
    {
        let report = keys.verify(input, &read_code()?, password)?;
        println!(
            "Verified {} edits in {} streams.",
            report.entries, report.streams
        );
        return Ok(());
    }
    let (output, address, direct) = match command {
        [output, endpoint] => (output, endpoint, false),
        [output, flag, host] if flag == "--direct" => (output, host, true),
        _ => anyhow::bail!(HELP),
    };
    ensure!(!output.as_encoded_bytes().starts_with(b"--"), HELP);
    let endpoint = address.to_str().context("Enter a relay address.")?;
    if !direct {
        ensure!(
            LinkCode::supports(endpoint)
                && endpoint.starts_with("wss://")
                && Transport::parse(endpoint) == Some(Transport::Proxy),
            "Use a secure relay address ending in /v1/live or choose --direct."
        );
    }
    let output = Path::new(output);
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
        keys.restore_direct(input, output, endpoint, &recovery, request)?
    } else {
        keys.restore(input, output, endpoint, &recovery, request)?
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
