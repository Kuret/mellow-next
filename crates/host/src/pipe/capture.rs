//! Closing a view removes its normal route immediately. Keep a separate
//! acknowledgment for any camera or microphone grant, even if the command
//! writer or the helper UI thread stalls during shutdown.
use mellow_surface::{CaptureEvent, CaptureRequest, ViewId};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const RELEASE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Watch(Mutex<BTreeMap<ViewId, Entry>>);
struct Entry {
    request: CaptureRequest,
    granted: bool,
    closing: Option<Instant>,
}

impl Watch {
    pub fn observe(&self, id: ViewId, event: &CaptureEvent) {
        let mut entries = self.0.lock().unwrap();
        match event {
            CaptureEvent::Asked(request) => {
                entries.entry(id).or_insert_with(|| Entry {
                    request: request.clone(),
                    granted: false,
                    closing: None,
                });
            }
            CaptureEvent::Ended(key) if entries.get(&id).is_some_and(|e| e.request.id == *key) => {
                entries.remove(&id);
            }
            _ => {}
        }
    }

    pub fn authorize(&self, id: ViewId, request: &CaptureRequest) -> bool {
        let mut entries = self.0.lock().unwrap();
        let Some(entry) = entries.get_mut(&id) else {
            return false;
        };
        if entry.granted || entry.closing.is_some() || &entry.request != request {
            return false;
        }
        entry.granted = true;
        true
    }

    pub fn close(&self, id: ViewId, now: Instant) {
        if let Some(entry) = self.0.lock().unwrap().get_mut(&id) {
            entry.closing.get_or_insert(now);
        }
    }
    pub fn closed(&self, id: ViewId) {
        self.0.lock().unwrap().remove(&id);
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
    pub fn releasing(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .values()
            .any(|e| e.granted && e.closing.is_some())
    }
    pub fn overdue(&self, now: Instant) -> bool {
        self.0.lock().unwrap().values().any(|e| {
            e.granted
                && e.closing
                    .is_some_and(|at| now.saturating_duration_since(at) >= RELEASE)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::Devices;
    #[test]
    fn only_a_matching_close_or_release_clears_the_deadline() {
        let watch = Watch::default();
        let id = ViewId::MIN;
        let other = ViewId::new(2).unwrap();
        let now = Instant::now();
        let r = CaptureRequest {
            id,
            origin: "https://team.test".into(),
            devices: Devices::Camera,
        };
        let asked = CaptureEvent::Asked(r.clone());
        watch.observe(id, &asked);
        assert!(!watch.authorize(other, &r));
        assert!(!watch.authorize(
            id,
            &CaptureRequest {
                devices: Devices::Both,
                ..r.clone()
            }
        ));
        assert!(watch.authorize(id, &r));
        assert!(!watch.authorize(id, &r));
        assert!(!watch.releasing());
        assert!(!watch.overdue(now + RELEASE));
        watch.close(id, now);
        assert!(watch.releasing());
        assert!(!watch.overdue(now));
        watch.close(id, now + RELEASE);
        watch.observe(id, &CaptureEvent::Ended(other));
        watch.closed(other);
        assert!(watch.overdue(now + RELEASE));
        watch.closed(id);
        assert!(!watch.releasing());
        assert!(!watch.overdue(now + RELEASE));
        watch.observe(id, &asked);
        assert!(watch.authorize(id, &r));
        watch.close(id, now);
        watch.observe(id, &CaptureEvent::Ended(id));
        assert!(!watch.overdue(now + RELEASE));
        watch.observe(id, &asked);
        watch.close(id, now);
        assert!(!watch.authorize(id, &r));
        assert!(!watch.releasing());
    }
}
