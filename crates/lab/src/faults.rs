//! Reproducible operation choices and delivery schedules. Keys, nonces and
//! operation IDs still come from the normal production randomness sources.
use anyhow::{Context, Result, bail, ensure};
use mellow_model::{
    Axis, Command, Conflict, Engine, HOME, Id, Item, Model, Pane, Parent, Placement, Target,
};
use mellow_relay::{Commit, Log};
use mellow_sync::{Binding, Key, LostEdit, Replica};
use mellow_wire::{Entry, Envelope, Stop};
use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};
use serde_json::json;
use std::{collections::VecDeque, path::Path};

const N: usize = 5;

#[derive(Clone, Copy, Debug)]
enum Layout {
    Panes,
    Swap,
    Divider,
    Essentials,
    Space,
}

const LAYOUTS: [Layout; 5] = [
    Layout::Panes,
    Layout::Swap,
    Layout::Divider,
    Layout::Essentials,
    Layout::Space,
];

/// One edit in three takes the next turn from `LAYOUTS`.
const TURN: u64 = 3;

fn tabs(tree: &Pane) -> Vec<Id> {
    let mut ids = Vec::new();
    tree.visit(&mut |id| ids.push(id));
    ids
}

fn dividers(tree: &Pane) -> Vec<Id> {
    let Pane::Split {
        divider,
        first,
        second,
        ..
    } = tree
    else {
        return vec![];
    };
    let mut ids = vec![*divider];
    ids.extend(dividers(first));
    ids.extend(dividers(second));
    ids
}

fn swap(tree: &mut Pane, target: Id) -> bool {
    let Pane::Split {
        divider,
        first,
        second,
        ..
    } = tree
    else {
        return false;
    };
    if *divider == target {
        std::mem::swap(first, second);
        return true;
    }
    swap(first, target) || swap(second, target)
}

/// Every command is valid in `view`. A turn without a suitable split, tab
/// or Space creates one, so a later turn can use it.
fn arrange(rng: &mut StdRng, view: &Model, step: u64) -> Command {
    let next = Id::from_u128(step as u128 + 1);
    let unique = |n| Id::from_u128((step as u128 + 1) << 64 | n);
    let open = |at| Command::Open {
        id: next,
        at,
        title: format!("Page {step}"),
        url: format!("https://example.test/{step}"),
    };
    let listed: Vec<_> = view
        .nodes
        .keys()
        .copied()
        .filter(|id| !view.essentials.contains(id))
        .collect();
    let loose: Vec<_> = listed
        .iter()
        .copied()
        .filter(|&id| view.tab(id).is_some() && !view.grids.values().any(|g| g.tree.contains(id)))
        .collect();
    let loose_in = |space| -> Vec<Id> {
        loose
            .iter()
            .copied()
            .filter(|&id| view.space_of(id) == Some(space))
            .collect()
    };
    let turn = LAYOUTS[(step / TURN) as usize % LAYOUTS.len()];
    match turn {
        Layout::Essentials => {
            let end = Placement {
                parent: Parent::Essentials,
                ..Placement::end(HOME)
            };
            let ids = &view.essentials;
            let (id, at) = if ids.len() < 2 || (ids.len() < 5 && rng.gen_bool(0.3)) {
                let Some(&id) = loose.choose(rng) else {
                    return open(end);
                };
                (id, end)
            } else {
                let a = rng.gen_range(0..ids.len() - 1);
                let b = rng.gen_range(a + 1..ids.len());
                if rng.gen_bool(0.5) {
                    let before = Some(ids[a]);
                    (ids[b], Placement { before, ..end })
                } else {
                    let after = Some(ids[b]);
                    (ids[a], Placement { after, ..end })
                }
            };
            let prior = view.nodes[&id].parent.revision;
            return Command::Move { id, prior, at };
        }
        Layout::Space => {
            if view.spaces.len() < 3 {
                return Command::CreateSpace {
                    id: next,
                    name: format!("Space {step}"),
                };
            }
            let Some(&id) = listed.choose(rng) else {
                return open(Placement::end(HOME));
            };
            let from = view.space_of(id);
            let others: Vec<_> = view
                .spaces
                .keys()
                .copied()
                .filter(|&space| Some(space) != from)
                .collect();
            let mut at = Placement::end(*others.choose(rng).unwrap());
            at.before = view.children(at.parent).choose(rng).copied();
            let prior = view.nodes[&id].parent.revision;
            return Command::Move { id, prior, at };
        }
        Layout::Panes | Layout::Swap | Layout::Divider => {}
    }
    let axis = if rng.gen_bool(0.5) {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    let grids: Vec<_> = view.grids.iter().collect();
    let Some(&(&id, grid)) = grids.choose(rng) else {
        let Some(&tab) = loose.choose(rng) else {
            return open(Placement::end(HOME));
        };
        let space = view.space_of(tab).unwrap();
        let mut others = loose_in(space);
        others.retain(|&id| id != tab);
        let Some(&other) = others.choose(rng) else {
            return open(Placement::end(space));
        };
        let mut tree = Pane::Tab {
            pane: unique(2),
            tab,
        };
        tree.split(tab, other, axis, unique(1), unique(3));
        return Command::Grid {
            id: next,
            space,
            prior: None,
            tree: Some(tree),
        };
    };
    let mut tree = grid.tree.clone();
    let shown = tabs(&tree);
    let pane = *shown.choose(rng).unwrap();
    let divider = *dividers(&tree).choose(rng).unwrap();
    match turn {
        Layout::Panes if shown.len() < 4 => {
            let Some(&added) = loose_in(grid.space).choose(rng) else {
                return open(Placement::end(grid.space));
            };
            tree.split(pane, added, axis, unique(1), unique(2));
        }
        Layout::Panes => tree = tree.detach(pane).unwrap(),
        Layout::Swap => {
            swap(&mut tree, divider);
        }
        _ => {
            tree.set_divider(divider, rng.gen_range(10..=90), axis);
        }
    }
    Command::Grid {
        id,
        space: grid.space,
        prior: Some(grid.revision),
        tree: Some(tree),
    }
}

/// What an accepted edit did to the shared state, whichever draw made it.
fn effect(before: &Model, after: &Model, command: &Command) -> Option<Layout> {
    match command {
        Command::Grid {
            id,
            tree: Some(next),
            ..
        } => {
            let old = &before.grids.get(id)?.tree;
            let (was, now) = (tabs(old), tabs(next));
            if was.len() != now.len() {
                Some(Layout::Panes)
            } else if was != now {
                Some(Layout::Swap)
            } else {
                (old != next).then_some(Layout::Divider)
            }
        }
        Command::Move { id, .. } => {
            match (
                before.essentials.contains(id),
                after.essentials.contains(id),
            ) {
                (true, true) => {
                    (before.essentials != after.essentials).then_some(Layout::Essentials)
                }
                (false, false) => {
                    (before.space_of(*id) != after.space_of(*id)).then_some(Layout::Space)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn choose(rng: &mut StdRng, view: &Model, step: u64) -> Command {
    if step % TURN == TURN - 1 {
        return arrange(rng, view, step);
    }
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
        at.space = view.space_of(folder).unwrap();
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
        return Command::close(id);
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
        3 | 4 if all.len() > 4 => return Command::close(id),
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
                    space: old.space,
                    prior: Some(old.revision),
                    tree: None,
                };
            }
            let mut candidates: Vec<_> = all
                .iter()
                .copied()
                .filter(|&id| {
                    view.tab(id).is_some()
                        && view.space_of(id) == Some(HOME)
                        && !view.essentials.contains(&id)
                        && !view.grids.values().any(|g| g.tree.contains(id))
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
    schedule(seed, actions).map(drop)
}

/// Returns how many edits of each kind in `LAYOUTS` changed the shared state.
fn schedule(seed: u64, actions: u64) -> Result<[u64; LAYOUTS.len()]> {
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
    let mut matching_layouts = 0;
    let mut layouts = [0; LAYOUTS.len()];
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
                // Two offline peers can make the very same swap. A stale
                // revision needs no recovery if every pane, divider and size
                // is already in place in the intended Space.
                if let Command::Grid {
                    id,
                    space,
                    prior: Some(_),
                    tree: Some(tree),
                } = &command
                    && reference
                        .grids
                        .get(id)
                        .is_some_and(|g| g.space == *space && g.tree == *tree)
                {
                    ensure!(
                        reason == Conflict::Stale,
                        "Unexpected rejection of a matching layout."
                    );
                    matching_layouts += 1;
                } else {
                    lost[i].push(LostEdit {
                        op: header.op,
                        reason,
                        command,
                    });
                }
            } else if let Some(kind) = effect(&before, &reference, &command) {
                layouts[kind as usize] += 1;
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
                "Incomplete replay."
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
    let [panes, swaps, dividers, essentials, spaces] = layouts;
    println!(
        "{}",
        json!({"scope":"sqlite_fault_schedule","seed":seed,"clients":N,"actions":steps,"rounds":rounds,
        "dropped_receipts":dropped,"duplicate_deliveries":duplicated,"gaps_rejected":gaps,
        "matching_layouts":matching_layouts,"pane_edits":panes,"pane_swaps":swaps,"divider_changes":dividers,
        "essentials_reorders":essentials,"space_moves":spaces,
        "recovered_conflicts":lost.iter().map(Vec::len).sum::<usize>(),"converged":true})
    );
    Ok(layouts)
}

#[cfg(test)]
mod tests {
    use super::{LAYOUTS, schedule};

    #[test]
    fn seeded_five_peer_schedule() {
        for seed in [42, 67890] {
            let counts = schedule(seed, 250).unwrap();
            for (kind, count) in LAYOUTS.iter().zip(counts) {
                assert!(count > 0, "Seed {seed} never applied {kind:?}: {counts:?}");
            }
        }
    }
}
