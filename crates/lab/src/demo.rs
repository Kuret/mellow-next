//! One command for a disposable same-machine trial. Bind before writing any
//! credentials so that another local listener can never take the chosen port.
mod direct;
use crate::traffic::Traffic;
use anyhow::{Context, Result, ensure};
use axum::serve::ListenerExt;
use mellow_relay::{Log, router};
use std::{env, path::Path};
use tokio::{net::TcpListener, process::Command, task::JoinSet};

struct Local {
    listener: TcpListener,
    log: Log,
    identity: Option<mellow_wire::direct::Identity>,
    _link: Option<super::network::Link>,
}

async fn prepare(
    profiles: &Path,
    count: usize,
    rtt: Option<u64>,
    direct_tls: bool,
) -> Result<Local> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let server = listener.local_addr()?;
    let link = match rtt {
        Some(ms) => Some(super::network::Link::start(server, ms).await?),
        None => None,
    };
    let address = link.as_ref().map_or(server, |link| link.address);
    let identity = if direct_tls {
        Some(direct::provision(profiles, &listener, address, count).await?)
    } else {
        super::setup(profiles, &format!("ws://{address}/v1/live"), count)?;
        None
    };
    let log = Log::open(&profiles.join("relay.sqlite"))?;
    Ok(Local {
        listener,
        log,
        identity,
        _link: link,
    })
}

async fn serve(
    Local {
        listener,
        log,
        identity,
        _link,
    }: Local,
    traffic: Option<Traffic>,
) -> Result<()> {
    if let Some(identity) = identity {
        if let Some(stats) = traffic {
            return mellow_relay::serve_direct_local(listener, log, identity, move |tcp| {
                stats.measure(tcp)
            })
            .await;
        }
        return mellow_relay::serve_direct(listener, log, identity).await;
    }
    if let Some(stats) = traffic {
        return Ok(axum::serve(stats.listen(listener), router(log)).await?);
    }
    axum::serve(
        listener.tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        }),
        router(log),
    )
    .await?;
    Ok(())
}

pub async fn local(
    profiles: &Path,
    count: usize,
    rtt: Option<u64>,
    direct_tls: bool,
    traffic: Option<Traffic>,
) -> Result<()> {
    let server = serve(
        prepare(profiles, count, rtt, direct_tls).await?,
        traffic.clone(),
    );
    if let Some(stats) = traffic {
        // Only the explicit measurement mode takes control of stdin.
        let relay = tokio::spawn(server);
        for line in std::io::stdin().lines() {
            ensure!(line? == "traffic", "Expected a traffic request.");
            stats.report()?;
        }
        relay.abort();
    } else {
        server.await?;
    }
    Ok(())
}

/// Use a fresh loopback-only relay. The author sees exactly the profiles
/// created here, never a path to a user's existing account or site data.
pub async fn with_author(
    profiles: &Path,
    count: usize,
    rtt: Option<u64>,
    direct_tls: bool,
    traffic: Option<Traffic>,
) -> Result<()> {
    ensure!(matches!(count, 2 | 5), "Choose two or five test windows.");
    let server = prepare(profiles, count + 1, rtt, direct_tls).await?;
    let profile = serde_json::from_reader(std::fs::File::open(
        profiles.join(format!("peer-{}.mellow.json", count + 1)),
    )?)?;
    let relay = tokio::spawn(serve(server, traffic.clone()));
    let client = mellow_sync::Client::start(&profiles.join("author.sqlite"), profile)?;
    let result = super::bench::sidebar(client, traffic).await;
    relay.abort();
    result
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
    let server = serve(prepare(&profiles, count, None, false).await?, None);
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
