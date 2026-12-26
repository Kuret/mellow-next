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

/// All writers append to the same parent from one barrier. Only the end of
/// the batch is timed as a model convergence event. Watch receivers can skip
/// intermediate snapshots, so individual apply times would be misleading.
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

    let mut commits = vec![];
    for (index, id) in order.iter().enumerate() {
        let event = lab.commits.try_recv().context("Missing relay commit.")?;
        let (sender, tab, at, committed) =
            local.remove(&event.op).context("Unexpected operation.")?;
        ensure!(tab == *id, "Folder order differs from commit order.");
        let relay_us = event.at.duration_since(at).as_micros();
        commits.push(relay_us);
        writeln!(
            trace,
            "{}",
            json!({"seq":index+2,"sender":sender,"op":event.op,
            "start_us":at.duration_since(start).as_micros(),"local_us":committed.duration_since(at).as_micros(),
            "commit_us":relay_us,"sealed_bytes":event.sealed_bytes})
        )?;
    }
    trace.flush()?;
    commits.sort_unstable();
    let last = *finished.iter().max().unwrap();
    println!(
        "{}",
        json!({"scope":"concurrent_folder_websocket_sqlite","clients":count,"tabs":tabs,
        "converged":true,"total_us":last.duration_since(start).as_micros(),"after_last_save_us":last.saturating_duration_since(saved).as_micros(),
        "commit_p95_us":percentile(&commits,95),"commit_worst_us":commits.last()})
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
            counts[item["sender"].as_u64().unwrap() as usize] += 1;
        }
        assert_eq!(counts, [8, 8, 7, 7, 7]);
        assert!(burst(5, 37, &file).await.is_err());
    }
}
