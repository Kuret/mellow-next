use mellow_wire::Id;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Optional lab observer. A device is live once its initial replay has succeeded.
/// Several connections may briefly overlap during a reconnect.
#[derive(Clone, Default)]
pub struct Presence(Arc<Mutex<HashMap<Id, usize>>>);

impl Presence {
    pub fn connected(&self, device: Id) -> bool {
        self.0.lock().unwrap().contains_key(&device)
    }

    pub(super) fn enter(&self, device: Id) -> impl Drop + use<> {
        *self.0.lock().unwrap().entry(device).or_default() += 1;
        Connection(self.clone(), device)
    }
}

struct Connection(Presence, Id);

impl Drop for Connection {
    fn drop(&mut self) {
        let Self(presence, device) = self;
        let mut active = presence.0.lock().unwrap();
        if let Some(count) = active.get_mut(device) {
            *count -= 1;
            if *count == 0 {
                active.remove(device);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_an_old_connection_keeps_the_replacement_live() {
        let devices = Presence::default();
        let id = Id::new_v4();
        let first = devices.enter(id);
        let next = devices.enter(id);
        drop(first);
        assert!(devices.connected(id));
        assert!(!devices.connected(Id::new_v4()));
        drop(next);
        assert!(!devices.connected(id));
    }
}
