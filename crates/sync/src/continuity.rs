//! The relay is shared by ordinary and isolated Spaces. A restored copy can
//! be missing just one stream. Share only opaque positions and the decision
//! across connections. Neither the browser model nor a Space key is needed.
use crate::{Interruption, client::Shared};
use mellow_wire::{Id, Position, Seq, Stop, Stream};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Check {
    Waiting(Option<Interruption>),
    Ready,
    Paused(Stop),
}

#[derive(Clone)]
pub(crate) struct Continuity {
    decision: watch::Sender<Check>,
    switching: watch::Sender<bool>,
    pub(crate) connections: Arc<tokio::sync::RwLock<()>>,
    positions: Arc<Mutex<BTreeMap<Id, Position>>>,
}

impl Shared {
    pub fn continuity(&self) -> &Continuity {
        self.continuity.get_or_init(|| {
            // A standalone child test client has no ordinary connection.
            // App profiles register every child with inherit_delivery
            // before enabling it, including previously locked receivers.
            let initial = if self.parent.is_some() {
                Check::Ready
            } else {
                Check::Waiting(None)
            };
            Continuity {
                decision: watch::channel(initial).0,
                switching: watch::channel(false).0,
                connections: Arc::default(),
                positions: Arc::default(),
            }
        })
    }

    // Until the ordinary stream has verified this server, the other streams
    // can't dial it. Report why they're waiting without copying contact times
    // or letting a later failure affect a stream that can already connect.
    pub fn waiting_for_account(&self, cause: Interruption) {
        if self.parent.is_none() {
            self.continuity().decision.send_if_modified(|check| {
                let Check::Waiting(last) = check else {
                    return false;
                };
                last.replace(cause) != Some(cause)
            });
        }
    }

    pub fn verified_account(&self) {
        if self.parent.is_none() {
            self.continuity().decision.send_if_modified(|check| {
                if !matches!(check, Check::Waiting(_)) {
                    return false;
                }
                *check = Check::Ready;
                true
            });
        }
    }

    pub fn stopped(&self, reason: Stop) {
        if matches!(reason, Stop::Rollback | Stop::WrongStream)
            || (self.parent.is_none() && reason == Stop::Access)
        {
            // A network change or a new child must never clear this. Opening
            // the profile afresh checks the relay against its saved tip again.
            self.continuity().decision.send_if_modified(|check| {
                if matches!(check, Check::Paused(_)) {
                    return false;
                }
                *check = Check::Paused(reason);
                true
            });
        } else {
            // A version or validation problem belongs to its own stream.
            self.verified_account();
        }
    }
}

// Cancelling a change before the journal commit resumes the old
// connections. Only an explicit success resets a previous identity pause.
pub(crate) struct Switch<'a>(&'a Continuity);
impl Switch<'_> {
    pub fn confirmed(&self) {
        self.0.decision.send_replace(Check::Waiting(None));
    }
}
impl Drop for Switch<'_> {
    fn drop(&mut self) {
        self.0.switching.send_replace(false);
    }
}

impl Continuity {
    pub fn switching(&self) -> watch::Receiver<bool> {
        self.switching.subscribe()
    }
    pub fn begin_switch(&self) -> Option<Switch<'_>> {
        self.switching
            .send_if_modified(|busy| {
                if *busy {
                    return false;
                }
                *busy = true;
                true
            })
            .then(|| Switch(self))
    }

    pub fn remember(&self, stream: Stream, seq: Seq, op: Id) {
        let mut positions = self.positions.lock().unwrap();
        if positions.get(&stream.scope).is_none_or(|old| old.seq < seq) {
            positions.insert(
                stream.scope,
                Position {
                    scope: stream.scope,
                    epoch: stream.epoch,
                    seq,
                    op,
                },
            );
        }
    }

    pub fn load(&self, db: &crate::Replica) -> anyhow::Result<()> {
        if let Some(op) = db.received_op()? {
            self.remember(db.binding().stream, db.received(), op);
        }
        Ok(())
    }

    /// Keep the full overlap check for our own stream. Each sibling costs
    /// only one previously disclosed position in the existing handshake.
    pub fn positions(&self) -> Vec<Position> {
        self.positions.lock().unwrap().values().copied().collect()
    }

    pub fn siblings(&self, current: Id) -> Vec<Position> {
        self.positions
            .lock()
            .unwrap()
            .values()
            .filter(|position| position.scope != current)
            .copied()
            .collect()
    }

    pub fn subscribe(&self) -> watch::Receiver<Check> {
        self.decision.subscribe()
    }

    pub fn paused(&self) -> bool {
        matches!(*self.decision.borrow(), Check::Paused(_))
    }
}
