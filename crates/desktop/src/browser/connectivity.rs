//! Check for routing changes without probing any external service. Desktop
//! notifications include changes unrelated to the relay, so check the live
//! socket before replacing it. The regular transport also works without OS
//! notifications (e.g. a sandbox with no access to routing sockets).
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

use std::time::{Duration, SystemTime};

pub(super) struct Watch {
    listener: Option<system::Routes>,
    timing: Timing,
}

impl Watch {
    pub(super) fn start() -> Self {
        Self {
            listener: system::Routes::open(),
            timing: Timing::new(SystemTime::now()),
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        self.timing.check(SystemTime::now(), || {
            self.listener.as_mut().is_some_and(system::Routes::changed)
        })
    }
}

struct Timing {
    checked: SystemTime,
    next: SystemTime,
    pending: bool,
}

impl Timing {
    fn new(now: SystemTime) -> Self {
        Self {
            checked: now,
            next: now,
            pending: false,
        }
    }

    fn check(&mut self, now: SystemTime, changed: impl FnOnce() -> bool) -> bool {
        // Instant can stop during suspend. Clock adjustments are harmless:
        // they only cause a single extra ping to the authenticated relay.
        let elapsed = now.duration_since(self.checked);
        if matches!(elapsed, Ok(d) if d < Duration::from_millis(100)) {
            return false;
        }
        self.checked = now;
        let wake = !matches!(elapsed, Ok(d) if d < Duration::from_secs(2));
        self.pending |= changed();
        if wake || (self.pending && now >= self.next) {
            // One handoff typically updates multiple addresses and routes.
            self.next = now + Duration::from_secs(1);
            self.pending = false;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_a_burst_and_check_the_last_path() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(30);
        let at = |n| start + Duration::from_millis(n);
        let mut clock = Timing::new(start);
        assert!(!clock.check(at(80), || panic!()));
        assert!(clock.check(at(100), || true));
        assert!(!clock.check(at(210), || true));
        assert!(!clock.check(at(900), || true));
        assert!(clock.check(at(1100), || false));
        assert!(!clock.check(at(2400), || false));
    }

    #[test]
    fn sleep_and_wall_clock_adjustments_work_without_a_route_socket() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(30);
        let mut clock = Timing::new(start);
        assert!(!clock.check(start + Duration::from_secs(1), || false));
        assert!(clock.check(start + Duration::from_secs(5), || false));
        assert!(clock.check(start, || false));
        assert!(!clock.check(start + Duration::from_secs(1), || false));
    }
}
