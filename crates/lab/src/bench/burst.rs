use super::{Lab, id, percentile, until};
use anyhow::{Context, Result, ensure};
use mellow_model::{Command, HOME, Parent, Placement};
use serde_json::json;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::Barrier,
    thread,
    time::Instant,
};

/// The first published snapshot we observe at or beyond an edit is a
/// conservative upper bound on model visibility. A slow observer may see
/// multiple consecutive positions at once. It must still account for each.
fn observe(
    peer: &mellow_sync::Client,
    tabs: usize,
) -> tokio::task::JoinHandle<Result<Vec<Instant>>> {
    let mut changes = peer.subscribe();
    tokio::spawn(async move {
        let mut applied = Vec::with_capacity(tabs);
        while applied.len() < tabs {
            changes.changed().await?;
            let state = changes.borrow_and_update();
            ensure!(
                state.connection == mellow_sync::Connection::Connected,
                "A burst participant disconnected."
            );
            let entries = state.applied as usize - 1; // The parent folder is position one.
            ensure!(
                (applied.len()..=tabs).contains(&entries),
                "Unexpected burst cursor."
            );
            applied.resize(entries, state.changed_at);
        }
        Ok(applied)
    })
}

/// All writers append to the same parent from one barrier.
pub async fn burst(count: usize, tabs: usize, path: &Path) -> Result<()> {
    ensure!(
        (2..=32).contains(&count) && (count..=5000).contains(&tabs),
        "Invalid burst size."
    );
    let mut trace = BufWriter::new(File::create_new(path)?);
    let mut lab = Lab::start(count, path, None, tabs + 1).await?;
    let folder = id(1);
    let parent = Parent::Folder(folder);
    let create = lab.peers[0].edit(Command::Folder {
        id: folder,
        title: "Shared folder".into(),
        at: Placement::end(HOME),
    })?;
    for p in &lab.peers {
        until(p, |s| s.applied == 1 && s.pending == 0).await?;
    }
    ensure!(
        lab.commits.try_recv()?.op == create,
        "Missing folder commit."
    );
    let observers: Vec<_> = lab.peers.iter().map(|p| observe(p, tabs)).collect();
    let barrier = Barrier::new(count);
    let start = Instant::now();
    let mut local = thread::scope(|scope| {
        let writers: Vec<_> = lab
            .peers
            .iter()
            .enumerate()
            .map(|(sender, client)| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let mut writes = vec![];
                    barrier.wait();
                    for n in (sender..tabs).step_by(count) {
                        let tab = id(n as u128 + 2);
                        let command = Command::Open {
                            id: tab,
                            title: format!("Tab {n}"),
                            url: format!("https://example.test/{n}"),
                            at: Placement {
                                parent,
                                ..Placement::end(HOME)
                            },
                        };
                        let at = Instant::now();
                        let op = client.edit(command)?;
                        writes.push((op, (sender, tab, at, Instant::now())));
                    }
                    Ok::<_, anyhow::Error>(writes)
                })
            })
            .collect();
        let mut local = HashMap::new();
        for writer in writers {
            local.extend(
                writer
                    .join()
                    .map_err(|_| anyhow::anyhow!("A writer stopped."))??,
            );
        }
        Ok::<_, anyhow::Error>(local)
    })?;
    let saved = local.values().map(|(_, _, _, t)| *t).max().unwrap();
    let mut finished = Vec::new();
    for peer in &lab.peers {
        let result = until(peer, |s| s.applied == tabs as u64 + 1 && s.pending == 0).await;
        if result.is_err() {
            writeln!(
                trace,
                "{}",
                json!({"failed":true,"elapsed_us":start.elapsed().as_micros()})
            )?;
            trace.flush()?;
        }
        let view = result?;
        ensure!(view.conflicts == 0, "Unexpected conflicts.");
        finished.push(view.changed_at);
    }
    let final_state = lab.peers[0].snapshot();
    let model = final_state.model.as_ref().unwrap();
    model.validate()?;
    let order = model.children(parent);
    ensure!(
        order.len() == tabs && local.len() == tabs,
        "Missing or duplicate tabs."
    );
    ensure!(
        lab.peers
            .iter()
            .all(|p| p.snapshot().model == final_state.model),
        "Peers disagree on the merged folder."
    );

    let mut received = Vec::with_capacity(count);
    for observer in observers {
        received.push(observer.await??);
    }
    let mut slowest = Vec::with_capacity(tabs);
    let mut commits = vec![];
    for (index, id) in order.iter().enumerate() {
        let event = lab.commits.try_recv().context("Missing relay commit.")?;
        let (sender, tab, at, committed) =
            local.remove(&event.op).context("Unexpected operation.")?;
        ensure!(tab == *id, "Folder order differs from commit order.");
        let relay_us = event.at.duration_since(at).as_micros();
        commits.push(relay_us);
        let apply: Vec<_> = received
            .iter()
            .map(|times| times[index].duration_since(at).as_micros())
            .collect();
        ensure!(
            apply.iter().all(|elapsed| *elapsed >= relay_us),
            "A peer applied an edit before the relay committed it."
        );
        let lag = apply
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != sender)
            .map(|(_, elapsed)| *elapsed)
            .max()
            .unwrap();
        slowest.push(lag);
        writeln!(
            trace,
            "{}",
            json!({"seq":index+2,"sender":sender,"op":event.op,
            "start_us":at.duration_since(start).as_micros(),"local_us":committed.duration_since(at).as_micros(),
            "commit_us":relay_us,"sealed_bytes":event.sealed_bytes,
            "peer_apply_upper_us":apply,"slowest_peer_upper_us":lag})
        )?;
    }
    trace.flush()?;
    commits.sort_unstable();
    slowest.sort_unstable();
    let last = *finished.iter().max().unwrap();
    println!(
        "{}",
        json!({"scope":"concurrent_folder_websocket_sqlite","clients":count,"tabs":tabs,
        "converged":true,"total_us":last.duration_since(start).as_micros(),"after_last_save_us":last.saturating_duration_since(saved).as_micros(),
        "commit_p95_us":percentile(&commits,95),"commit_worst_us":commits.last(),
        "peer_p95_upper_us":percentile(&slowest,95),"peer_worst_upper_us":slowest.last(),
        "one_second_misses":slowest.iter().filter(|t| **t >= 1_000_000).count()})
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_append_order_matches_the_relay() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("burst.jsonl");
        burst(5, 37, &file).await.unwrap();
        let body = std::fs::read_to_string(&file).unwrap();
        let mut counts = [0; 5];
        for (i, line) in body.lines().enumerate() {
            let item: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(item["seq"], i + 2);
            let sender = item["sender"].as_u64().unwrap() as usize;
            counts[sender] += 1;
            let times = item["peer_apply_upper_us"].as_array().unwrap();
            assert_eq!(times.len(), 5);
            let worst = times
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != sender)
                .map(|(_, v)| v.as_u64().unwrap())
                .max()
                .unwrap();
            assert_eq!(item["slowest_peer_upper_us"], worst);
            assert!(worst >= item["commit_us"].as_u64().unwrap());
        }
        assert_eq!(counts, [8, 8, 7, 7, 7]);
        assert!(burst(5, 37, &file).await.is_err());
    }
}
