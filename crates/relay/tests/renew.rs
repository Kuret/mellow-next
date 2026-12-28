#![cfg(target_os = "linux")]
//! Rehearse a key change through the actual listener and the operator commands.
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use mellow_relay::Log;
use mellow_wire::{
    Id,
    link::{
        Action, Authentication, Candidate, LinkCode, Reply, Request, ServerChange, Transport,
        VERSION,
    },
};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::{TlsConnector, client::TlsStream, rustls::pki_types::ServerName};
use tokio_tungstenite::{WebSocketStream, client_async};

struct Run(Child);
impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(dir: &Path, cmd: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mellow-relay"));
    command.env_clear().arg(cmd).arg(dir);
    command
}

fn run(dir: &Path, cmd: &str, args: &[&str]) -> Result<Output> {
    let out = command(dir, cmd).args(args).output()?;
    ensure!(out.status.success(), "{cmd} failed");
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("mellow-setup-"));
    }
    Ok(out)
}

fn start(dir: &Path) -> Result<(Run, String)> {
    let mut server = Run(command(dir, "serve-direct")
        .arg("127.0.0.1:0")
        .stdout(Stdio::piped())
        .spawn()?);
    let mut output = BufReader::new(server.0.stdout.take().unwrap());
    let mut line = String::new();
    for _ in 0..3 {
        line.clear();
        output.read_line(&mut line)?;
    }
    let bound = line
        .trim()
        .strip_prefix("Mellow relay listening with mutual TLS on ")
        .context("no listener")?;
    // Keep stdout open across the two reload notifications.
    server.0.stdout = Some(output.into_inner());
    Ok((server, bound.into()))
}

async fn connect(
    host: &str,
    endpoint: &str,
    secret: &str,
) -> Result<WebSocketStream<TlsStream<TcpStream>>> {
    let Authentication::Key { identity, pin } = Transport::parse(endpoint)
        .unwrap()
        .authenticate(secret)
        .unwrap()
    else {
        anyhow::bail!("wrong mode")
    };
    let tls = TlsConnector::from(Arc::new(identity.client(pin)?));
    let tcp = TcpStream::connect(host).await?;
    let socket = tls.connect(ServerName::try_from("127.0.0.1")?, tcp).await?;
    Ok(client_async(format!("wss://{host}/v1/live"), socket)
        .await?
        .0)
}

#[tokio::test]
async fn move_a_running_server_without_losing_a_device_or_reusing_a_key() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("relay");
    run(&dir, "init-direct", &["first.test:443"])?;
    assert!(!command(&dir, "renew-direct").output()?.status.success());
    let setup = fs::read_to_string(dir.join("setup-code.txt"))?;
    let code = LinkCode::parse(&setup).unwrap();
    let mode = code.transport();
    let Transport::Direct(pin) = mode else {
        panic!()
    };
    let original = Transport::server_id(pin);
    let ticket = code.ticket();
    let request = |action| Request {
        version: VERSION,
        ticket,
        action,
    };
    let mut db = Log::open(&dir.join("relay.sqlite"))?;
    let device = Id::new_v4();
    let secret = mode.issue();
    let credential = mode.credential(&secret).unwrap();
    assert!(
        db.register(
            ticket.permit,
            request(Action::Apply(Candidate {
                device,
                credential,
                proof: String::new()
            }))
        )? == Reply::Approved
    );
    assert!(db.register(credential, request(Action::Activate(device)))? == Reply::Active(device));
    assert!(!command(&dir, "server-code").output()?.status.success());
    let (mut server, host) = start(&dir)?;
    let address = |prior: &str, key: Option<&str>| -> Result<String> {
        let out = run(&dir, "server-code", key.as_slice())?;
        let change = ServerChange::parse(std::str::from_utf8(&out.stdout)?).unwrap();
        let next = change.destination(code.stream, prior).unwrap();
        let labels = std::str::from_utf8(&out.stderr)?;
        assert!(labels.contains(&change.previous_id()));
        assert!(labels.contains(&Transport::direct_label(next).unwrap()));
        assert!(!labels.contains("mellow-server-"));
        assert_eq!(
            format!("{next}\n"),
            fs::read_to_string(dir.join("endpoint"))?
        );
        Ok(next.into())
    };
    let mut old = connect(&host, &code.endpoint, &secret).await?;
    run(&dir, "renew-direct", &[])?;
    assert!(matches!(
        timeout(Duration::from_secs(2), old.next()).await?,
        None | Some(Err(_))
    ));
    assert!(connect(&host, &code.endpoint, &secret).await.is_err());
    let next = address(&code.endpoint, None)?;
    assert!(next.starts_with("wss://first.test/"));
    let mut current = connect(&host, &next, &secret).await?;
    assert!(!command(&dir, "server-qr").output()?.status.success());
    assert!(
        !command(&dir, "server-code")
            .arg("000000")
            .output()?
            .status
            .success()
    );
    run(&dir, "renew-direct", &["next.test:8445"])?;
    assert!(matches!(
        timeout(Duration::from_secs(2), current.next()).await?,
        None | Some(Err(_))
    ));
    let final_address = address(&next, None)?;
    assert_eq!(address(&code.endpoint, Some(&original))?, final_address);
    assert!(final_address.starts_with("wss://next.test:8445/"));
    assert!(connect(&host, &next, &secret).await.is_err());
    connect(&host, &final_address, &secret).await?;
    assert!(server.0.try_wait()?.is_none());
    run(&dir, "finish-direct", &[])?;
    assert!(!dir.join("setup-code.txt").exists());
    drop(server);
    let (_restart, host) = start(&dir)?;
    connect(&host, &final_address, &secret).await?;
    db.revoke(device)?;
    assert!(connect(&host, &final_address, &secret).await.is_err());
    Ok(())
}
