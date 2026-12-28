//! The relay is shared by ordinary and isolated Spaces. A restored copy can
//! be missing just one stream. Share only the continuity decision, never an
//! unlocked model, a password or a cursor, across those connections.
use crate::client::Shared;
use mellow_wire::Stop;
use tokio::sync::watch;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Check {
    Waiting,
    Ready,
    Paused(Stop),
}

#[derive(Clone)]
pub(crate) struct Continuity(watch::Sender<Check>);

impl Shared {
    pub fn continuity(&self) -> &Continuity {
        self.continuity.get_or_init(|| {
            // A standalone child test client has no ordinary connection.
            // App profiles register every child with inherit_delivery
            // before enabling it, including previously locked receivers.
            let initial = if self.parent.is_some() {
                Check::Ready
            } else {
                Check::Waiting
            };
            Continuity(watch::channel(initial).0)
        })
    }

    pub fn verified_account(&self) {
        if self.parent.is_none() {
            self.continuity().0.send_if_modified(|check| {
                if *check != Check::Waiting {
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
            self.continuity().0.send_if_modified(|check| {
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

impl Continuity {
    pub fn subscribe(&self) -> watch::Receiver<Check> {
        self.0.subscribe()
    }

    pub fn paused(&self) -> bool {
        matches!(*self.0.borrow(), Check::Paused(_))
    }
}
