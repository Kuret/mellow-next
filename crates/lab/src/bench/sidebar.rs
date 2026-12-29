//! Feed an offline browser 200 ordered edits, or reconnect their author.
//! Only the last one changes the tab list in the visible Space. Seeing
//! that row therefore proves the preceding 199 edits were replayed.

use super::{id, sample_in, until};
use anyhow::{Result, ensure};
use mellow_model::{Command, HOME, Model, Placement};
use mellow_sync::{Client, Connection};
use std::io::{self, Write};

const MISSED: u64 = 200;

fn edit(index: u64, model: &Model) -> Command {
    let space = id(6);
    if index == 0 {
        return Command::CreateSpace {
            id: space,
            name: "Fieldwork".into(),
        };
    }
    let round = index / MISSED;
    if index % MISSED == MISSED - 1 {
        let marker = id(1 << 96 | (round / 2) as u128);
        return if round.is_multiple_of(2) {
            Command::Open {
                id: marker,
                title: format!("Field journal {}", round / 2 + 1),
                url: format!("https://example.test/field/{round}"),
                at: Placement::end(HOME),
            }
        } else {
            Command::Close { id: marker }
        };
    }
    sample_in(index - round - 1, model, space).1
}

// The last root is the receipt visible on screen. Reaching it in the
// ordered stream proves all the tabs in the first folder were applied.
fn library(tabs: u64) -> impl Iterator<Item = Command> {
    let folder = id(2 << 96);
    let at = Placement::end(HOME);
    let archive = Command::Folder {
        id: folder,
        title: "Archive".into(),
        at,
    };
    let children = (1..=tabs).map(move |n| Command::Open {
        id: id((2 << 96) + n as u128),
        title: format!("Field notes {n}"),
        url: format!("https://example.test/notes/{n}"),
        at: Placement {
            parent: mellow_model::Parent::Folder(folder),
            ..at
        },
    });
    let receipt = Command::Folder {
        id: id(3 << 96),
        title: "Reading list".into(),
        at,
    };
    std::iter::once(archive)
        .chain(children)
        .chain(std::iter::once(receipt))
}

async fn seed(client: &Client, tabs: u64) -> Result<u64> {
    ensure!(
        (2..=10_000).contains(&tabs),
        "Choose between 2 and 10,000 tabs."
    );
    ensure!(
        client.snapshot().applied == 0,
        "Expected an empty display trial."
    );
    client.edit_batch(|_, push| {
        for command in library(tabs) {
            push(command);
        }
        Ok(())
    })?;
    let size = tabs + 2;
    let mut changes = client.subscribe();
    let state = tokio::time::timeout(
        std::time::Duration::from_secs(180),
        changes.wait_for(|s| {
            (s.applied >= size && s.pending == 0) || matches!(s.connection, Connection::Paused(_))
        }),
    )
    .await??;
    ensure!(
        state.applied == size && state.pending == 0 && state.conflicts == 0,
        "Could not load the test folder."
    );
    Ok(size)
}

pub async fn sidebar(client: Client, traffic: Option<crate::traffic::Traffic>) -> Result<()> {
    let state = until(&client, |s| s.connection == Connection::Connected).await?;
    ensure!(
        state.applied == 0 && state.pending == 0,
        "Expected an empty display trial."
    );
    println!("Ready");
    io::stdout().flush()?;
    // The local harness drives one batch at a time. It does not get
    // credentials from the user or accept arbitrary network commands.
    let mut round = 0;
    let mut offset = 0;
    let mut lines = io::stdin().lines();
    while let Some(line) = lines.next() {
        let line = line?;
        if line == "traffic"
            && let Some(stats) = &traffic
        {
            stats.report()?;
            continue;
        }
        if round == 0
            && offset == 0
            && let Some(n) = line.strip_prefix("folder ")
        {
            offset = seed(&client, n.parse()?).await?;
            println!("Seeded {offset}");
            io::stdout().flush()?;
            continue;
        }
        if offset != 0 && round == 0 && line == "detach" {
            client.set_online(false);
            until(&client, |s| s.connection == Connection::Offline).await?;
            println!("Detached");
            io::stdout().flush()?;
            continue;
        }
        ensure!(
            round < 1000 && client.network_enabled() && matches!(line.as_str(), "batch" | "queue"),
            "Expected a batch request."
        );
        let start = round * MISSED;
        round += 1;
        ensure!(
            client.snapshot().applied == offset + start,
            "The display trial received an unexpected edit."
        );
        let queue = line == "queue";
        if queue {
            client.set_online(false);
            until(&client, |s| s.connection == Connection::Offline).await?;
        }
        for i in start..start + MISSED {
            client.edit(edit(i, client.snapshot().model.as_deref().unwrap()))?;
        }
        let target = offset + start + MISSED;
        let mut connection = None;
        if queue {
            let state = client.snapshot();
            ensure!(
                state.applied == offset + start && state.pending as u64 == MISSED,
                "The offline queue changed before reconnecting."
            );
            println!("Queued {target}");
            io::stdout().flush()?;
            ensure!(
                lines.next().transpose()?.as_deref() == Some("reconnect"),
                "Expected a reconnect request."
            );
            let sockets = traffic.as_ref().map(|t| t.connections());
            let start = std::time::Instant::now();
            client.set_online(true);
            until(&client, |s| s.connection == Connection::Connected).await?;
            connection = Some((sockets, start, start.elapsed().as_micros()));
        }
        let state = until(&client, |s| s.applied == target && s.pending == 0).await?;
        ensure!(
            state.conflicts == 0,
            "Unexpected conflict in display trial."
        );
        if let Some((sockets, start, live)) = connection {
            let accepted = sockets.and_then(|count| traffic.as_ref()?.accepted_since(start, count));
            println!(
                "Upload {target} {}",
                serde_json::json!({"accept_us":accepted,"live_us":live,"confirmed_us":start.elapsed().as_micros()})
            );
        }
        println!("Applied {}", state.applied);
        io::stdout().flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_model::{Id, Parent};

    #[test]
    fn library_receipt_follows_all_children_without_changing_later_trials() {
        let mut model = Model::default();
        for (i, cmd) in library(1000).enumerate() {
            model.apply(Id::new_v4(), &cmd).unwrap();
            let root = model.children(Parent::Root(HOME));
            if root.len() == 2 {
                assert_eq!(i, 1001);
                assert_eq!(model.label(root[1]), Some("Reading list"));
                assert_eq!(model.children(Parent::Folder(root[0])).len(), 1000);
            } else {
                assert_eq!(root.len(), 1);
            }
        }
        for n in 0..MISSED * 2 {
            model.apply(Id::new_v4(), &edit(n, &model)).unwrap();
            assert_eq!(
                model.children(Parent::Root(HOME)).len() as u64,
                2 + ((n + 1) / MISSED) % 2,
            );
        }
        assert_eq!(model.children(Parent::Folder(id(2 << 96))).len(), 1000);
        model.validate().unwrap();
    }

    #[test]
    fn only_the_last_command_changes_the_visible_space() {
        let mut model = Model::default();
        for n in 0..MISSED * 6 {
            model.apply(Id::new_v4(), &edit(n, &model)).unwrap();
            model.validate().unwrap();
            let visible = model
                .nodes
                .values()
                .filter(|row| row.parent.value == Parent::Root(HOME))
                .count();
            assert_eq!(visible as u64, ((n + 1) / MISSED) % 2, "step {n}");
        }
    }
}
