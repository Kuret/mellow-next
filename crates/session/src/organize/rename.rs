//! Hold a name's revision from the time an editor opens until the writer saves it.
//! These links are local to the open session and contain no names.
use super::{EditScope, rename_space};
use crate::{Action, LabError, Session, navigation::space_id};
use mellow_model::{Command, Id, Model};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

// Forgetting an old link can only reject a rename. It never allows one.
const LINKS: usize = 64;

struct Link {
    prior: Id,
    saved: Id,
    order: u64,
}

#[derive(Default)]
pub(crate) struct Renames {
    // Separate from the links so opening an editor never waits for a save.
    order: AtomicU64,
    links: Mutex<VecDeque<Link>>,
}

/// The current name may differ from the one this ticket captured only by
/// earlier ticketed renames from this session. Links are in save order.
fn follows(links: &VecDeque<Link>, current: Id, prior: Id, order: u64) -> bool {
    let mut revision = current;
    for link in links.iter().rev() {
        if revision == prior {
            return true;
        }
        if link.saved == revision {
            if link.order >= order {
                return false;
            }
            revision = link.prior;
        }
    }
    revision == prior
}

fn revision(model: &Model, space: bool, id: Id) -> Result<Id, LabError> {
    if space {
        let space = model.spaces.get(&id).ok_or(LabError::Space)?;
        Ok(space.name.revision)
    } else {
        let node = model.nodes.get(&id).ok_or(LabError::Select)?;
        Ok(node.title.revision)
    }
}

/// Holds no shell state and does not keep its session open. A lock or a
/// profile change expires it, even if the session is unlocked again.
#[derive(uniffi::Object)]
pub struct RenameTicket {
    scope: EditScope,
    space: bool,
    id: Id,
    prior: Id,
    order: u64,
}

impl RenameTicket {
    fn command(&self, model: &Model, title: String) -> Result<Command, LabError> {
        if self.space {
            rename_space(model, self.id, &title)
        } else {
            let id = self.id.to_string();
            Ok(crate::sidebar::build(model, Action::Rename, &id, title)?.1)
        }
    }
}

#[uniffi::export]
impl Session {
    /// Call on the UI thread when the editor opens. This reads the
    /// snapshot without waiting for a write.
    pub fn begin_rename(
        self: Arc<Self>,
        space: bool,
        target: String,
    ) -> Result<Arc<RenameTicket>, LabError> {
        self.rename_field(space, &target).map(|(ticket, _)| ticket)
    }
}

impl Session {
    /// Fill the desktop editor from the same snapshot as its revision.
    pub fn rename_field(
        self: &Arc<Self>,
        space: bool,
        target: &str,
    ) -> Result<(Arc<RenameTicket>, String), LabError> {
        // Subscribe first. A lock during this call must expire the ticket.
        let scope = EditScope {
            session: Arc::downgrade(self),
            scope: self.client.edit_scope(),
        };
        let id: Id = if space {
            space_id(target)?
        } else {
            target.parse().map_err(|_| LabError::Select)?
        };
        let snap = self.visible_snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        let prior = revision(model, space, id)?;
        let name = if space {
            model.spaces[&id].name.value.clone()
        } else {
            model.nodes[&id].label().to_owned()
        };
        let ticket = Arc::new(RenameTicket {
            scope,
            space,
            id,
            prior,
            order: self.renames.order.fetch_add(1, Ordering::Relaxed),
        });
        Ok((ticket, name))
    }
}

#[uniffi::export]
impl RenameTicket {
    /// Call on the writer queue. NameChanged means nothing was saved. Show the current
    /// name and take a new ticket only when the user chooses to try again.
    /// A successful ticket can't save twice.
    pub fn save(&self, title: String) -> Result<(), LabError> {
        let session = self.scope.session.upgrade().ok_or(LabError::Locked)?;
        // Check an idle grant before taking the writer lock. Expiry takes
        // these locks in the same order and also expires the edit scope.
        session.require_unlocked()?;
        let mut links = session
            .renames
            .links
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        session
            .client
            .edit_batch(|model, push| {
                anyhow::ensure!(
                    matches!(self.scope.scope.has_changed(), Ok(false)),
                    LabError::Locked
                );
                let current = revision(model, self.space, self.id)?;
                anyhow::ensure!(
                    follows(&links, current, self.prior, self.order),
                    LabError::NameChanged
                );
                let saved = push(self.command(model, title)?);
                // If the transaction fails, no field ever has this revision.
                // Keep it even if only publishing the committed edit fails.
                if links.len() == LINKS {
                    links.pop_front();
                }
                links.push_back(Link {
                    prior: current,
                    saved,
                    order: self.order,
                });
                Ok(())
            })
            .map(|_| ())
            .map_err(|error| error.downcast().unwrap_or(LabError::Save))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DropTarget,
        peers::{paired, wait_for},
    };

    fn begin(s: &Arc<Session>, space: bool, id: &str) -> Arc<RenameTicket> {
        s.clone().begin_rename(space, id.into()).unwrap()
    }

    fn label(s: &Session, space: bool, id: &str) -> Option<String> {
        let snap = s.client.snapshot();
        let model = snap.model.as_ref()?;
        let id: Id = id.parse().ok()?;
        if space {
            Some(model.spaces.get(&id)?.name.value.clone())
        } else {
            Some(model.nodes.get(&id)?.title.value.clone())
        }
    }

    fn targets(s: &Session) -> [(bool, String); 3] {
        let folder = s
            .perform(Action::NewFolder, String::new(), "Folder".into())
            .unwrap();
        let tab = s
            .open_url(String::new(), "https://study.test/".into())
            .unwrap()
            .id;
        let space = s.create_space("Work".into()).unwrap();
        [(false, folder), (false, tab), (true, space)]
    }

    #[test]
    fn a_waiting_rename_cannot_replace_a_peer_name() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, laptop, phone) = paired(dir.path());
        for (space, id) in targets(&laptop) {
            let shows = |s: &Session, name: &str| {
                wait_for(name, || label(s, space, &id).as_deref() == Some(name))
            };
            wait_for("the shared item", || label(&phone, space, &id).is_some());
            let waiting = begin(&phone, space, &id);
            begin(&laptop, space, &id).save("Pier".into()).unwrap();
            shows(&phone, "Pier");
            let before = phone.client.snapshot();
            for _ in 0..2 {
                assert!(matches!(
                    waiting.save("Shore".into()),
                    Err(LabError::NameChanged)
                ));
            }
            let after = phone.client.snapshot();
            assert_eq!(after.model, before.model);
            assert_eq!(after.pending, before.pending);
            assert_eq!(after.conflicts, before.conflicts);

            // A deliberate retry starts from the name now on screen.
            let first = begin(&phone, space, &id);
            let second = begin(&phone, space, &id);
            first.save("Shore".into()).unwrap();
            shows(&laptop, "Shore");
            begin(&laptop, space, &id).save("Harbor".into()).unwrap();
            shows(&phone, "Harbor");
            // The local chain does not excuse the peer edit on top of it.
            assert!(matches!(
                second.save("Dune".into()),
                Err(LabError::NameChanged)
            ));
            assert_eq!(label(&phone, space, &id).as_deref(), Some("Harbor"));
        }
        task.abort();
    }

    #[test]
    fn queued_local_renames_keep_their_order_and_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        for (space, id) in targets(&s) {
            let [first, second, third, fourth] = [(); 4].map(|_| begin(&s, space, &id));
            first.save("One".into()).unwrap();
            if !space {
                s.relocate(id.clone(), DropTarget::Space, String::new())
                    .unwrap();
            }
            let before = s.client.snapshot();
            second.save("  Two  ".into()).unwrap();
            assert_eq!(label(&s, space, &id).as_deref(), Some("Two"));
            if !space {
                let after = s.client.snapshot();
                let key: Id = id.parse().unwrap();
                let old = &before.model.as_ref().unwrap().nodes[&key];
                let new = &after.model.as_ref().unwrap().nodes[&key];
                assert_eq!(new.parent, old.parent);
                assert_eq!(new.tab().map(|t| &t.url), old.tab().map(|t| &t.url));
            }
            // An invalid name leaves the ticket usable.
            assert!(matches!(fourth.save(" ".into()), Err(LabError::Name)));
            fourth.save("Four".into()).unwrap();
            for used in [first, third, fourth] {
                assert!(matches!(
                    used.save("Late".into()),
                    Err(LabError::NameChanged)
                ));
            }
            assert_eq!(label(&s, space, &id).as_deref(), Some("Four"));
        }
    }

    #[test]
    fn tickets_expire_with_their_session_and_target() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(Session::desktop(dir.path(), None).unwrap());
        let [_, (_, tab), (_, space)] = targets(&s);
        let closed = begin(&s, false, &tab);
        s.perform(Action::Close, tab, String::new()).unwrap();
        assert!(matches!(closed.save("Late".into()), Err(LabError::Select)));
        let removed = begin(&s, true, &space);
        s.remove_space(space).unwrap();
        assert!(matches!(removed.save("Late".into()), Err(LabError::Space)));

        let isolated = s.create_isolated("Journal".into()).unwrap();
        let password = "private synthetic river test phrase";
        let protected = s
            .create_protected(s.begin_protected().unwrap(), password.into())
            .unwrap();
        let sessions = [&s, &isolated, &protected];
        let waiting = sessions.map(|session| {
            begin(session, true, "").save("Current".into()).unwrap();
            assert_eq!(session.sidebar().space_name, "Current");
            begin(session, true, "")
        });
        s.lock().unwrap();
        for (session, ticket) in sessions.into_iter().zip(&waiting) {
            assert!(session.clone().begin_rename(true, String::new()).is_err());
            assert!(matches!(ticket.save("Late".into()), Err(LabError::Locked)));
        }
        s.unlock().unwrap();
        assert!(matches!(
            waiting[0].save("Late".into()),
            Err(LabError::Locked)
        ));
        assert_eq!(s.sidebar().space_name, "Current");
        let fresh = begin(&s, true, "");
        drop((isolated, protected));
        drop(s);
        assert!(matches!(fresh.save("Late".into()), Err(LabError::Locked)));
    }

    /// Editor and queued tickets both predate a peer name that arrives with the
    /// phone's own offline rename still pending.
    #[test]
    fn reconnecting_rejects_every_ticket_older_than_the_peer_name() {
        let dir = tempfile::tempdir().unwrap();
        let (_runtime, task, laptop, phone) = paired(dir.path());
        for (space, id) in targets(&laptop) {
            wait_for("the shared item", || label(&phone, space, &id).is_some());
            let lost = phone.client.snapshot().conflicts;
            // The editor opens here and stays open across the reconnect.
            let editor = begin(&phone, space, &id);
            phone.set_online(false);
            wait_for("the phone to go offline", || !phone.sidebar().connected);
            let saved = begin(&phone, space, &id);
            let queued = begin(&phone, space, &id);
            saved.save("Offline".into()).unwrap();

            begin(&laptop, space, &id).save("Peer".into()).unwrap();
            wait_for("the relay to accept the peer name", || {
                laptop.client.snapshot().pending == 0
            });
            phone.set_online(true);
            // The rebased offline rename loses and stays available for review.
            wait_for("the offline rename to lose", || {
                let snap = phone.client.snapshot();
                snap.pending == 0 && snap.conflicts == lost + 1
            });
            let before = phone.client.snapshot();
            for _ in 0..2 {
                for ticket in [&editor, &saved, &queued] {
                    assert!(matches!(
                        ticket.save("Late".into()),
                        Err(LabError::NameChanged)
                    ));
                }
            }
            let after = phone.client.snapshot();
            assert_eq!(after.model, before.model);
            assert_eq!(after.pending, before.pending);
            assert_eq!(after.conflicts, before.conflicts);
            assert_eq!(label(&phone, space, &id).as_deref(), Some("Peer"));
        }
        task.abort();
    }
}
