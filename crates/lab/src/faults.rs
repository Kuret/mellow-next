//! Reproducible operation choices and delivery schedules. Keys, nonces and
//! operation IDs still come from the normal production randomness sources.
use anyhow::{Context, Result, bail, ensure};
use mellow_model::{Axis, Command, Engine, HOME, Id, Item, Model, Pane, Parent, Placement, Target};
use mellow_relay::{Commit, Log};
use mellow_sync::{Binding, Key, LostEdit, Replica};
use mellow_wire::{Entry, Envelope, Stop};
use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};
use serde_json::json;
use std::{collections::VecDeque, path::Path};

const N: usize = 5;

fn choose(rng: &mut StdRng, view: &Model, step: u64) -> Command {
    let next = Id::from_u128(step as u128 + 1);
    let all: Vec<_> = view.nodes.keys().copied().collect();
    let folders: Vec<_> = view
        .nodes
        .iter()
        .filter_map(|(&k, n)| matches!(n.item, Item::Folder(_)).then_some(k))
        .collect();
    let mut at = Placement::end(HOME);
    if let Some(&folder) = folders.choose(rng)
        && rng.gen_bool(0.65)
    {
        at.parent = Parent::Folder(folder);
    }
    at.before = view.children(at.parent).choose(rng).copied();
    let open = || Command::Open {
        id: next,
        at,
        title: format!("Page {step}"),
        url: format!("https://example.test/{step}"),
    };
    if all.is_empty() {
        return open();
    }
    let id = *all.choose(rng).unwrap();
    let node = &view.nodes[&id];
    let choice = rng.gen_range(0..14u8);
    if all.len() > 64 && choice < 4 {
        return Command::Close { id };
    }
    match choice {
        0 | 1 => return open(),
        2 => {
            return Command::Folder {
                id: next,
                at,
                title: format!("Folder {step}"),
            };
        }
        3 | 4 if all.len() > 4 => return Command::Close { id },
        5 | 6 => {
            return Command::Move {
                id,
                prior: node.parent.revision,
                at,
            };
        }
        7 | 8 if let Some(tab) = view.tab(id) => {
            return Command::Navigate {
                id,
                prior: tab.url.revision,
                url: format!("https://new.test/{step}"),
            };
        }
        9 if let Some(tab) = view.tab(id) => {
            return Command::Engine {
                target: Target::Tab(id),
                prior: tab.engine.revision,
                requested: Some(if step.is_multiple_of(2) {
                    Engine::Chromium
                } else {
                    Engine::Gecko
                }),
            };
        }
        10 | 11 => {
            if let Some((&id, old)) = view.grids.iter().next()
                && rng.gen_bool(0.55)
            {
                return Command::Grid {
                    id,
                    space: HOME,
                    prior: Some(old.revision),
                    tree: None,
                };
            }
            let mut candidates: Vec<_> = all
                .iter()
                .copied()
                .filter(|&id| {
                    view.tab(id).is_some() && !view.grids.values().any(|g| g.tree.contains(id))
                })
                .collect();
            candidates.shuffle(rng);
            if let [a, b, ..] = candidates.as_slice() {
                let unique = |n| Id::from_u128((step as u128 + 1) << 64 | n);
                let leaf = |n, tab| {
                    Box::new(Pane::Tab {
                        pane: unique(n),
                        tab,
                    })
                };
                return Command::Grid {
                    id: next,
                    space: HOME,
                    prior: None,
                    tree: Some(Pane::Split {
                        divider: unique(1),
                        axis: Axis::Horizontal,
                        first_percent: rng.gen_range(10..=90),
                        first: leaf(2, *a),
                        second: leaf(3, *b),
                    }),
                };
            }
        }
        _ => {}
    }
    Command::Rename {
        id,
        prior: node.title.revision,
        title: format!("Renamed {step}"),
    }
}

fn reopen(root: &Path, who: usize, binding: Binding, key: &Key) -> Result<Replica> {
    Replica::open(
        &root.join(format!("{who}.sqlite")),
        binding,
        Key::decode(&key.encode())?,
    )
}

fn check_retry(log: &mut Log, env: &Envelope, seq: u64) -> Result<()> {
    let h = env.header;
    ensure!(
        matches!(log.append(h.author,h.stream,env.clone())?,Ok(Commit::Duplicate(s)) if s==seq),
        "Retry changed the committed order."
    );
    Ok(())
}

pub fn run(seed: u64, actions: u64) -> Result<()> {
    ensure!((1..=100_000).contains(&actions), "Invalid fault run size.");
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = root.join("relay.sqlite");
    let mut log = Log::create(&db)?;
    let stream = log.add_stream()?;
    let key = Key::generate();
    let mut rng = StdRng::seed_from_u64(seed);
    let mut peers = Vec::new();
    for i in 0..N {
        let (device, _) = log.enroll(stream)?;
        peers.push(reopen(root, i, Binding { device, stream }, &key)?);
    }
    let backup = root.join("backup.sqlite");
    log.backup(&backup)?;
    let mut reference = Model::default();
    let mut lost: [Vec<LostEdit>; N] = std::array::from_fn(|_| vec![]);
    let (mut steps, mut rounds, mut dropped, mut gaps, mut duplicated) = (0, 0, 0, 0, 0);
    while steps < actions {
        let size = rng.gen_range(10..=31).min(actions - steps);
        let mut queues: [VecDeque<(Envelope, Command)>; N] =
            std::array::from_fn(|_| VecDeque::new());
        for step in steps..steps + size {
            let i = rng.gen_range(0..N);
            let peer = &mut peers[i];
            let view = peer.view().unwrap();
            let command = loop {
                let candidate = choose(&mut rng, view, step);
                if view
                    .clone()
                    .apply(Id::from_u128(u128::MAX), &candidate)
                    .is_ok()
                {
                    break candidate;
                }
            };
            let env = peer
                .local(command.clone())
                .with_context(|| format!("Local edit {step}."))?;
            peer.view().unwrap().validate()?;
            queues[i].push_back((env, command));
        }
        // Lose the process that was holding a local queue, before transmission.
        let restarted = rng.gen_range(0..N);
        peers[restarted] = reopen(root, restarted, peers[restarted].binding(), &key)?;
        ensure!(
            peers[restarted].pending()?
                == queues[restarted]
                    .iter()
                    .map(|(e, _)| e.clone())
                    .collect::<Vec<_>>(),
            "Restart lost an offline operation."
        );
        let mut order = Vec::<Entry>::new();
        while order.len() < size as usize {
            let i = rng.gen_range(0..N);
            let Some((envelope, command)) = queues[i].pop_front() else {
                continue;
            };
            let header = envelope.header;
            let Ok(Commit::Fresh(e)) = log.append(header.author, stream, envelope)? else {
                bail!("New operation rejected.")
            };
            ensure!(e.seq == steps + order.len() as u64 + 1, "Sequence gap.");
            let before = reference.clone();
            if let Err(reason) = reference.apply(header.op, &command) {
                ensure!(reference == before, "A rejected edit changed shared state.");
                lost[i].push(LostEdit {
                    op: header.op,
                    reason,
                    command,
                });
            }
            reference.validate()?;
            if rng.gen_bool(0.5) {
                dropped += 1;
                check_retry(&mut log, &e.envelope, e.seq)?;
            } else {
                peers[i].receipt(header.op, e.seq)?;
            }
            order.push(e);
        }
        // A sender loses its receipt. Reopen the relay after its durable commit.
        log = Log::open(&db)?;
        let last = order.last().unwrap();
        check_retry(&mut log, &last.envelope, last.seq)?;
        steps += size;
        let locked = rng.gen_range(0..N);
        peers[locked].lock();
        for (i, p) in peers.iter_mut().enumerate() {
            let cursor = p.received();
            if size > 1 {
                ensure!(
                    p.receive(order[1].clone()).is_err() && p.received() == cursor,
                    "Applied a gap."
                );
                gaps += 1;
            }
            let replay = log
                .read(p.binding().device, stream, cursor, steps)?
                .map_err(|why| anyhow::anyhow!("Replay failed ({why:?})."))?;
            ensure!(replay == order, "Replay changed after the relay restarted.");
            for e in replay {
                p.receive(e.clone())?;
                if rng.gen_bool(0.33) {
                    p.receive(e)?;
                    duplicated += 1;
                }
                if let Some(v) = p.view() {
                    v.validate()?
                }
            }
            if i == locked {
                ensure!(
                    p.view().is_none() && p.applied() == cursor && p.received() == steps,
                    "Locked data was applied."
                );
                p.unlock(Key::decode(&key.encode())?)?;
            }
            ensure!(
                p.received() == steps && p.applied() == steps && p.pending_count()? == 0,
                "Incomplete integration."
            );
            ensure!(
                p.view() == Some(&reference) && p.lost() == Some(lost[i].as_slice()),
                "Divergence at edit {steps} on peer {i}."
            );
            if rng.gen_bool(0.4) {
                p.checkpoint()?;
            }
        }
        rounds += 1;
    }
    // A stale backup must never silently become authoritative.
    let restored = Log::open(&backup)?;
    for (i, peer) in peers.iter().enumerate() {
        let binding = peer.binding();
        let recovered = reopen(root, i, binding, &key)?;
        ensure!(
            recovered.view() == Some(&reference) && recovered.lost() == Some(lost[i].as_slice()),
            "Reopen changed a replica."
        );
        ensure!(
            restored.follow(binding.device, stream, steps)? == Err(Stop::Rollback),
            "Accepted a rolled-back relay."
        );
    }
    let revoked = peers[0].binding().device;
    log.revoke(revoked)?;
    ensure!(
        log.follow(revoked, stream, 0)? == Err(Stop::Access),
        "Revocation failed."
    );
    println!(
        "{}",
        json!({"scope":"sqlite_fault_schedule","seed":seed,"clients":N,"actions":steps,"rounds":rounds,
        "dropped_receipts":dropped,"duplicate_deliveries":duplicated,"gaps_rejected":gaps,
        "recovered_conflicts":lost.iter().map(Vec::len).sum::<usize>(),"converged":true})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn seeded_five_peer_schedule() {
        for seed in [42, 67890] {
            super::run(seed, 125).unwrap()
        }
    }
}
