use std::{
    cell::Cell,
    time::{Duration, Instant},
};

// The outer widget adopts the new monitor scale before a remote document
// paints at that density. The first correctly sized buffer can therefore
// contain a smaller image with a white strip down the right and bottom.
// Let that buffer be superseded in the existing one-frame slot. A static
// page may supply only one buffer, so never require another paint.
#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Ready,
    AwaitingFrame,
    Settling(Instant),
}

#[derive(Default)]
pub(in crate::pipe) struct Monitor(Cell<Phase>);

impl Monitor {
    pub(in crate::pipe) fn changed(&self) {
        self.0.set(Phase::AwaitingFrame);
    }

    pub(in crate::pipe) fn ready(&self, now: Instant) -> bool {
        match self.0.get() {
            Phase::Ready => true,
            Phase::AwaitingFrame => {
                self.0.set(Phase::Settling(now + Duration::from_millis(45)));
                false
            }
            Phase::Settling(until) if now < until => false,
            Phase::Settling(_) => {
                self.0.set(Phase::Ready);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
