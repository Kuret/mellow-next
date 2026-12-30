//! A resize can coexist with a change to another divider or a detach that
//! keeps this divider. Retry once without changing replay on older clients.
//! All failures leave the original edit available for explicit review.
use super::{Command, Conflict, Envelope, Id, Replica, Seq, check_header};
use crate::recovery::reviews::{DECISIONS, Decisions};
use mellow_model::Pane;

// A longer chain falls back to review. Never scan the journal by time or
// sequence range on the socket path.
const MAX_CHANGES: usize = 16;

impl Replica {
    fn recorded_layout(
        &self,
        revision: Id,
        grid: Id,
        space: Id,
    ) -> Option<(Seq, Option<Id>, Pane)> {
        let (seq, bytes): (Seq, Vec<u8>) = self
            .db
            .query_row(
                "SELECT seq,envelope FROM journal WHERE op=? AND seq IS NOT NULL",
                [revision.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()?;
        let envelope: Envelope = serde_json::from_slice(&bytes).ok()?;
        let header = envelope.header;
        check_header(&header, self.binding).ok()?;
        if header.op != revision || seq == 0 || seq > self.received {
            return None;
        }
        let decoded: Command = self
            .state
            .as_ref()?
            .key
            .open(("command", header), &envelope.sealed)
            .ok()?;
        match decoded {
            Command::Grid {
                id,
                space: origin,
                prior,
                tree: Some(tree),
            } if id == grid && origin == space => Some((seq, prior, tree)),
            _ => None,
        }
    }

    fn merged_layout(&self, command: &Command) -> Option<Command> {
        let Command::Grid {
            id,
            space,
            prior: Some(base),
            tree: Some(requested),
        } = command
        else {
            return None;
        };
        let current = self.view()?.grids.get(id)?;
        if current.space != *space {
            return None;
        }
        let mut revision = current.revision;
        let mut newer = Seq::MAX;
        let mut versions = Vec::new();
        // Follow the exact accepted ancestry. A close, move, import gap or
        // earlier rejected local operation breaks the chain.
        for _ in 0..=MAX_CHANGES {
            let (seq, prior, tree) = self.recorded_layout(revision, *id, *space)?;
            if seq >= newer || (versions.is_empty() && tree != current.tree) {
                return None;
            }
            if revision == *base {
                let merged = tree.merge_resize(requested, versions.iter().rev())?;
                return Some(Command::Grid {
                    id: *id,
                    space: *space,
                    prior: Some(current.revision),
                    tree: Some(merged),
                });
            }
            versions.push(tree);
            newer = seq;
            revision = prior?;
        }
        None
    }

    pub(crate) fn merge_last_resize(&mut self, before: usize) -> Option<Envelope> {
        let state = self.state.as_ref()?;
        if state.base.lost.len() != before + 1 || !state.pending.is_empty() {
            return None;
        }
        let entry = state.base.lost.last()?;
        if entry.reason != Conflict::Stale || !matches!(entry.command, Command::Grid { .. }) {
            return None;
        }
        let mut decisions: Decisions = self.read_local(DECISIONS).ok()?;
        if decisions.contains(&entry.op) || decisions.automatic == Some(entry.op) {
            return None;
        }
        let merged = self.merged_layout(&entry.command)?;
        let op = Id::new_v4();
        decisions.record(&state.base.lost, entry.op);
        // Only one automatic edit can be outstanding, as pending must be
        // empty above. If it loses another race it needs human review.
        decisions.automatic = Some(op);
        let sealed = self.records().ok()?.seal(DECISIONS, &decisions).ok()?;
        self.local_transaction([(op, merged)], Some((DECISIONS, sealed)))
            .ok()
    }
}
