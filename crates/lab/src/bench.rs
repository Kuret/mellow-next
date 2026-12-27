use anyhow::{Context, Result, bail, ensure};
use axum::serve::ListenerExt;
use mellow_model::{Axis, Command, Engine, HOME, Id, Model, Pane, Parent, Placement, Target};
use mellow_relay::{Log, traced_router};
use mellow_sync::{Client, Connection, Snapshot};
use serde_json::json;
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};

const DEADLINE: Duration = Duration::from_secs(10);

async fn until(client: &Client, test: impl Fn(&Snapshot) -> bool) -> Result<Arc<Snapshot>> {
    let mut changes = client.subscribe();
    let state = timeout(
        DEADLINE,
        changes.wait_for(|snap| test(snap) || matches!(snap.connection, Connection::Paused(_))),
    )
    .await
    .context("Peer timeout.")??
    .clone();
    ensure!(test(&state), "Peer stopped at {:?}.", state.connection);
    Ok(state)
}

fn id(n: u128) -> Id {
    Id::from_u128(n)
}
fn sample(step: u64, view: &Model) -> (&'static str, Command) {
    sample_in(step, view, HOME)
}
fn sample_in(step: u64, view: &Model, space: Id) -> (&'static str, Command) {
    let root = Placement::end(space);
    let nested = Placement {
        parent: Parent::Folder(id(1)),
        ..root
    };
    let inside = Placement {
        parent: Parent::Folder(id(2)),
        ..root
    };
    if step == 0 || step == 1 {
        return (
            "folder",
            Command::Folder {
                id: id(1 + step as u128),
                at: if step == 0 { root } else { nested },
                title: format!("Group {step}"),
            },
        );
    }
    let open = |n| {
        (
            "open",
            Command::Open {
                id: id(n),
                title: format!("Tab {step}"),
                url: format!("https://example.test/{step}"),
                at: root,
            },
        )
    };
    if step < 5 {
        return open(step as u128 + 1);
    }
    let slot = (step - 5) % 10;
    let cycle = (step - 5) / 10;
    let transient = 100 + cycle as u128;
    let tab = id(3);
    match slot {
        0 => open(transient),
        1 => (
            "rename",
            Command::Rename {
                id: tab,
                prior: view.nodes[&tab].title.revision,
                title: format!("Edit {cycle}"),
            },
        ),
        2 | 8 => (
            "move",
            Command::Move {
                id: tab,
                prior: view.nodes[&tab].parent.revision,
                at: if slot == 2 {
                    inside
                } else {
                    Placement {
                        before: Some(id(5)),
                        ..root
                    }
                },
            },
        ),
        3 => (
            "navigate",
            Command::Navigate {
                id: tab,
                prior: view.tab(tab).unwrap().url.revision,
                url: format!("https://changed.test/{cycle}"),
            },
        ),
        4..=6 => {
            let grid = id(1_000_000 + cycle as u128);
            let tree = (slot != 6).then(|| Pane::Split {
                divider: id(20),
                axis: Axis::Horizontal,
                first_percent: if slot == 4 { 40 } else { 60 },
                first: Box::new(Pane::Tab { pane: id(21), tab }),
                second: Box::new(Pane::Tab {
                    pane: id(22),
                    tab: id(4),
                }),
            });
            (
                "grid",
                Command::Grid {
                    id: grid,
                    space,
                    prior: view.grids.get(&grid).map(|g| g.revision),
                    tree,
                },
            )
        }
        7 => (
            "engine",
            Command::Engine {
                target: Target::Tab(tab),
                prior: view.tab(tab).unwrap().engine.revision,
                requested: if cycle.is_multiple_of(2) {
                    Some(Engine::Gecko)
                } else {
                    None
                },
            },
        ),
        _ => ("close", Command::Close { id: id(transient) }),
    }
}

fn percentile(values: &[u128], pct: usize) -> u128 {
    values[(values.len() * pct).div_ceil(100) - 1]
}

struct Lab {
    peers: Vec<Client>,
    commits: mpsc::Receiver<mellow_relay::CommitTrace>,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
    link: Option<super::network::Link>,
    _directory: tempfile::TempDir,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Lab {
    async fn start(
        count: usize,
        path: &Path,
        rtt_ms: Option<u64>,
        trace_capacity: usize,
    ) -> Result<Self> {
        let stage = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let root = tempfile::tempdir_in(stage)?;
        let mut relay = Log::create(&root.path().join("relay.sqlite"))?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let server = listener.local_addr()?;
        let link = match rtt_ms {
            Some(ms) => Some(super::network::Link::start(server, ms).await?),
            None => None,
        };
        let address = link.as_ref().map_or(server, |link| link.address);
        let endpoint = format!("ws://{address}/v1/live");
        let profiles = super::profiles(&mut relay, &endpoint, count)?;
        let (events, commits) = mpsc::channel(trace_capacity);
        let server = tokio::spawn(async move {
            axum::serve(
                listener.tap_io(|tcp| {
                    let _ = tcp.set_nodelay(true);
                }),
                traced_router(relay, Some(events)),
            )
            .await
        });
        let peers = profiles
            .into_iter()
            .enumerate()
            .map(|(i, profile)| Client::start(&root.path().join(format!("{i}.sqlite")), profile))
            .collect::<Result<Vec<_>>>()?;
        for p in &peers {
            until(p, |s| s.connection == Connection::Connected).await?;
        }

        Ok(Self {
            peers,
            commits,
            server,
            link,
            _directory: root,
        })
    }
}

pub async fn resume(count: usize, rounds: u64, path: &Path) -> Result<()> {
    const MISSED: u64 = 200;
    ensure!(
        (2..=32).contains(&count) && (1..=1000).contains(&rounds),
        "Invalid resume run size."
    );
    let mut trace = BufWriter::new(File::create_new(path)?);
    let mut lab = Lab::start(count, path, None, 16).await?;
    lab.commits.close();
    let mut timings = Vec::new();
    for round in 0..rounds {
        let offline = round as usize % count;
        let peer = &lab.peers[offline];
        let author = &lab.peers[(offline + 1) % count];
        peer.set_online(false);
        until(peer, |s| s.connection == Connection::Offline).await?;
        let cursor = round * MISSED;
        for step in cursor..cursor + MISSED {
            let (_, command) = sample(step, author.snapshot().model.as_deref().unwrap());
            author.edit(command)?;
        }
        let target = cursor + MISSED;
        for (i, p) in lab.peers.iter().enumerate() {
            if i != offline {
                until(p, |s| s.applied == target && s.pending == 0).await?;
            }
        }
        ensure!(
            peer.snapshot().applied == cursor,
            "Peer received edits while offline."
        );
        let now = Instant::now();
        peer.set_online(true);
        let caught = until(peer, |s| {
            s.applied == target && s.connection == Connection::Connected
        })
        .await;
        let elapsed = now.elapsed().as_micros();
        let correct = caught.is_ok_and(|s| {
            s.model == author.snapshot().model && s.pending == 0 && s.conflicts == 0
        });
        writeln!(
            trace,
            "{}",
            json!({"trial":round+1,"peer":offline,"from":cursor,"through":target,
            "elapsed_us":elapsed,"converged":correct})
        )?;
        trace.flush()?;
        ensure!(correct, "Resume trial {} failed or timed out.", round + 1);
        timings.push(elapsed);
    }
    timings.sort_unstable();
    println!(
        "{}",
        json!({"metric":"warm_resume_to_model","scope":"local_websocket_sqlite","clients":count,
        "rounds":rounds,"missed_per_trial":MISSED,"p50_us":percentile(&timings,50),"p95_us":percentile(&timings,95),
        "p99_us":percentile(&timings,99),"worst_us":timings.last(),"one_second_misses":timings.iter().filter(|t|**t>=1_000_000).count()})
    );
    Ok(())
}

pub async fn run(count: usize, actions: u64, path: &Path, rtt_ms: Option<u64>) -> Result<()> {
    ensure!(
        (2..=32).contains(&count) && actions > 0 && actions <= 1_000_000,
        "Invalid run size."
    );
    let mut trace = BufWriter::new(File::create_new(path)?);
    let mut lab = Lab::start(count, path, rtt_ms, 16).await?;
    let byte_count = || lab.link.as_ref().map(super::network::Link::bytes);
    let initial_bytes = byte_count();
    let commits = &mut lab.commits;
    let peers = &lab.peers;
    let mut timings = Vec::new();
    let start = Instant::now();
    for step in 0..actions {
        let sender = step as usize % count;
        let (kind, command) = sample(step, peers[sender].snapshot().model.as_deref().unwrap());
        let tick = Instant::now();
        let op = peers[sender].edit(command)?;
        let saved = tick.elapsed().as_micros();
        let seq = step + 1;
        let mut applied = vec![];
        let result = timeout(DEADLINE, async {
            let committed = commits.recv().await.context("Relay exited.")?;
            ensure!(committed.op == op, "Unexpected operation.");
            for p in peers {
                let snap = until(p, |s| s.applied == seq && s.pending == 0).await?;
                ensure!(
                    snap.last_edit == Some(op) && snap.conflicts == 0,
                    "Unexpected rebase."
                );
                applied.push(snap.changed_at.duration_since(tick).as_micros());
            }
            Ok::<_, anyhow::Error>(committed)
        })
        .await;
        let Ok(Ok(committed)) = result else {
            writeln!(
                trace,
                "{}",
                json!({"seq":seq,"sender":sender,"op":op,"failed":true,"elapsed_us":tick.elapsed().as_micros()})
            )?;
            trace.flush()?;
            bail!("Action {seq} failed or timed out. The incomplete run cannot pass.");
        };
        let slowest = applied
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != sender)
            .map(|(_, v)| *v)
            .max()
            .unwrap();
        timings.push(slowest);
        writeln!(
            trace,
            "{}",
            json!({"seq":seq,"op":op,"edit":kind,"sender":sender,"local_us":saved,
            "commit_us":committed.at.duration_since(tick).as_micros(),"sealed_bytes":committed.sealed_bytes,
            "apply_us":applied,"slowest_peer_us":slowest})
        )?;
    }
    trace.flush()?;
    let reference = peers[0].snapshot();
    reference.model.as_ref().unwrap().validate()?;
    for peer in peers {
        ensure!(
            peer.snapshot().model == reference.model,
            "Clients diverged."
        );
        peer.checkpoint()?;
    }
    let seconds = start.elapsed().as_secs_f64();
    let bytes = byte_count()
        .zip(initial_bytes)
        .map(|(end, start)| end - start);
    let scope = if rtt_ms.is_some() {
        "delayed_loopback_websocket_sqlite"
    } else {
        "local_websocket_sqlite"
    };
    timings.sort_unstable();
    println!(
        "{}",
        json!({"metric":"slowest_peer_model_apply","scope":scope,"clients":count,
        "simulated_max_rtt_ms":rtt_ms,"websocket_bytes":bytes,
        "actions":actions,"seconds":seconds,"p50_us":percentile(&timings,50),"p95_us":percentile(&timings,95),
        "p99_us":percentile(&timings,99),"worst_us":timings.last(),"one_second_misses":timings.iter().filter(|t|**t>=1_000_000).count()})
    );

    Ok(())
}

mod burst;
mod sidebar;
pub use burst::burst;
pub use sidebar::sidebar;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workload_preserves_invariants() {
        let mut model = Model::default();
        for n in 0..105 {
            let (_, command) = sample(n, &model);
            model.apply(Id::new_v4(), &command).unwrap();
            model.validate().unwrap();
        }
    }
}
