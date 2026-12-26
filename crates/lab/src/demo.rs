//! One command for a disposable same-machine trial. Bind before writing any
//! credentials so that another local listener can never take the chosen port.
use anyhow::{Context, Result, ensure};
use axum::serve::ListenerExt;
use mellow_relay::{Log, router};
use std::{env, path::Path};
use tokio::{net::TcpListener, process::Command, task::JoinSet};

async fn prepare(profiles: &Path, count: usize) -> Result<(TcpListener, Log)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = format!("ws://{}/v1/live", listener.local_addr()?);
    super::setup(profiles, &endpoint, count)?;
    let log = Log::open(&profiles.join("relay.sqlite"))?;
    Ok((listener, log))
}

async fn serve((listener, log): (TcpListener, Log)) -> std::io::Result<()> {
    axum::serve(
        listener.tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        }),
        router(log),
    )
    .await
}

pub async fn local(profiles: &Path, count: usize) -> Result<()> {
    serve(prepare(profiles, count).await?).await?;
    Ok(())
}

pub async fn run(count: usize) -> Result<()> {
    ensure!(matches!(count, 2 | 5), "Choose two or five test windows.");
    let desktop =
        env::current_exe()?.with_file_name(format!("mellow-desktop{}", env::consts::EXE_SUFFIX));
    ensure!(
        desktop.is_file(),
        "Build mellow-desktop beside mellow-lab first."
    );
    let root = tempfile::Builder::new().prefix("mellow-demo-").tempdir()?;
    let profiles = root.path().join("profiles");
    let server = serve(prepare(&profiles, count).await?);
    println!("This demo is temporary. Closing all windows deletes the test profiles.");
    let mut windows = JoinSet::new();
    for index in 1..=count {
        let mut child = Command::new(&desktop)
            .arg("--data")
            .arg(root.path().join(format!("device-{index}")))
            .arg("--profile")
            .arg(profiles.join(format!("peer-{index}.mellow.json")))
            .arg("--name")
            .arg(format!("Demo {index}"))
            .kill_on_drop(true)
            .spawn()
            .context("Could not start the desktop lab.")?;
        windows.spawn(async move { child.wait().await });
    }
    tokio::select! {
        result = server => result?,
        result = tokio::signal::ctrl_c() => result?,
        result = async {
            while let Some(next) = windows.join_next().await {
                let status = next??;
                ensure!(status.success(), "A demo window exited with {status}.");
            }
            Ok::<_, anyhow::Error>(())
        } => result?,
    }
    windows.shutdown().await;
    Ok(())
}
