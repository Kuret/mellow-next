//! Feed an offline browser 200 ordered edits on an otherwise idle relay.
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
    for line in io::stdin().lines() {
        let line = line?;
        if line == "traffic"
            && let Some(stats) = &traffic
        {
            stats.report()?;
            continue;
        }
        ensure!(round < 1000 && line == "batch", "Expected a batch request.");
        let start = round * MISSED;
        round += 1;
        ensure!(
            client.snapshot().applied == start,
            "The display trial received an unexpected edit."
        );
        for i in start..start + MISSED {
            client.edit(edit(i, client.snapshot().model.as_deref().unwrap()))?;
        }
        let state = until(&client, |s| s.applied == start + MISSED && s.pending == 0).await?;
        ensure!(
            state.conflicts == 0,
            "Unexpected conflict in display trial."
        );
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
