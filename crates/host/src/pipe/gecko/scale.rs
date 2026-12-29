use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

// A GTK toplevel can have the new pixel dimensions while the content
// process is still painting at the old monitor density. The latest frame
// stays in the normal one-frame slot until the transition completes.
#[derive(Default)]
pub(in crate::pipe) struct Monitor {
    native: bool,
    state: Mutex<Scale>,
}

#[derive(Default)]
struct Scale {
    #[cfg(target_os = "linux")]
    ticket: u32,
    transition: Option<Change>,
}

#[derive(Default)]
struct Change {
    first: Option<Instant>,
    receipt: Option<(Instant, u8)>,
}

impl Monitor {
    pub(in crate::pipe) fn new(native: bool) -> Self {
        Self {
            native,
            ..Self::default()
        }
    }

    pub(in crate::pipe) fn changed(&self) {
        self.state.lock().unwrap().transition = Some(Change::default());
    }

    pub(in crate::pipe) fn ready(&self, now: Instant) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(change) = &mut state.transition else {
            return true;
        };
        let first = *change.first.get_or_insert(now);
        let elapsed = now.saturating_duration_since(first);
        if elapsed < Duration::from_millis(45) {
            return false;
        }
        // The paint receipt travels independently of the Wayland buffers.
        // One frame may still be in the middle of a copy when it arrives.
        // Static pages can stop committing altogether. Bound both waits
        // so older helpers and a paused debugger can still display a page.
        if self.native
            && elapsed < Duration::from_millis(1250)
            && change.receipt.is_none_or(|(received, frames)| {
                frames < 2 && now.saturating_duration_since(received) < Duration::from_millis(120)
            })
        {
            return false;
        }
        state.transition = None;
        true
    }
}

#[cfg(target_os = "linux")]
impl Monitor {
    pub(in crate::pipe) fn queued(&self) {
        let mut state = self.state.lock().unwrap();
        if self.native && state.transition.is_some() {
            state.ticket = state.ticket.wrapping_add(1).max(1);
            state.transition = Some(Change::default());
        }
    }

    pub(in crate::pipe) fn ticket(&self) -> Option<std::num::NonZeroU32> {
        let state = self.state.lock().unwrap();
        state.transition.as_ref()?;
        std::num::NonZeroU32::new(state.ticket)
    }

    pub(in crate::pipe) fn painted(&self, ticket: std::num::NonZeroU32, now: Instant) {
        let mut state = self.state.lock().unwrap();
        if state.ticket == ticket.get()
            && let Some(change) = &mut state.transition
        {
            change.receipt.get_or_insert((now, 0));
        }
    }

    pub(in crate::pipe) fn published(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(change) = &mut state.transition
            && let Some((_, count)) = &mut change.receipt
        {
            *count = count.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn old_receipts_cannot_release_another_layout() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let monitor = Monitor::new(true);
        monitor.queued();
        assert_eq!(monitor.ticket(), None);
        monitor.changed();
        monitor.queued();
        let old = monitor.ticket().unwrap();
        monitor.queued();
        let current = monitor.ticket().unwrap();
        assert_ne!(old, current);
        assert!(!monitor.ready(start));
        monitor.painted(old, at(10));
        monitor.published();
        monitor.published();
        assert!(!monitor.ready(at(200)));
        monitor.painted(current, at(210));
        monitor.published();
        assert!(!monitor.ready(at(230)));
        monitor.painted(current, at(235));
        monitor.published();
        assert!(monitor.ready(at(250)));
        assert!(monitor.ticket().is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_static_page_can_settle_without_a_second_frame() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let monitor = Monitor::new(true);
        monitor.changed();
        monitor.queued();
        assert!(!monitor.ready(start));
        let ticket = monitor.ticket().unwrap();
        monitor.painted(ticket, at(10));
        assert!(!monitor.ready(at(129)));
        assert!(monitor.ready(at(130)));
        monitor.changed();
        monitor.queued();
        assert!(!monitor.ready(at(200)));
        assert!(!monitor.ready(at(1300)));
        assert!(monitor.ready(at(1450)));
    }

    #[test]
    fn only_a_density_change_waits_for_the_document_to_catch_up() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let monitor = Monitor::default();
        assert!(monitor.ready(start));
        monitor.changed();
        // A slow renderer gets the same interval from the first matching frame.
        assert!(!monitor.ready(at(200)));
        assert!(!monitor.ready(at(216)));
        monitor.changed();
        assert!(!monitor.ready(at(256)));
        assert!(!monitor.ready(at(273)));
        assert!(monitor.ready(at(306)));
        assert!(monitor.ready(at(307)));
    }
}
