//! Responsive pages can be completely still. Check the browser or document
//! thread directly and give it a fresh interval after suspend or occlusion.
use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_secs(2);
const LIMIT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(super) struct Health {
    serial: u32,
    watch: Option<Watch>,
    stalled: Option<Instant>,
}

struct Watch {
    document: bool,
    last_poll: Instant,
    last_alive: Instant,
    sent: Option<Instant>,
}

impl Health {
    pub(super) fn stalled(&self) -> Option<Instant> {
        self.stalled
    }

    pub(super) fn pause(&mut self) {
        // Keep any existing warning until the visible page actually replies.
        self.watch = None;
    }

    pub(super) fn check(&mut self, now: Instant, document: bool) -> Option<NonZeroU32> {
        let w = self.watch.get_or_insert(Watch {
            document,
            last_poll: now,
            last_alive: now,
            sent: None,
        });
        if now.duration_since(w.last_poll) > PERIOD * 2 || w.document != document {
            w.last_alive = now;
            w.sent = None;
            w.document = document;
        }
        w.last_poll = now;
        if now.duration_since(w.last_alive) >= LIMIT {
            self.stalled.get_or_insert(now);
        }
        if w.sent.is_some_and(|at| now.duration_since(at) < PERIOD) {
            return None;
        }
        self.serial = self.serial.wrapping_add(1).max(1);
        w.sent = Some(now);
        NonZeroU32::new(self.serial)
    }

    pub(super) fn reply(&mut self, id: NonZeroU32, now: Instant) {
        if id.get() == self.serial
            && let Some(w) = &mut self.watch
            && w.sent.is_some_and(|at| now.duration_since(at) < PERIOD * 2)
        {
            w.last_alive = now;
            self.stalled = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_recent_response_can_uncover_a_stalled_document() {
        let mut h = Health::default();
        let start = Instant::now();
        let early = h.check(start, true).unwrap();
        assert_eq!(h.check(start + Duration::from_millis(900), true), None);
        for i in 1..4 {
            h.check(start + PERIOD * i, true).unwrap();
            assert!(h.stalled().is_none());
        }
        let current = h.check(start + LIMIT, true).unwrap();
        assert_eq!(h.stalled(), Some(start + LIMIT));
        h.reply(early, start + LIMIT);
        assert!(h.stalled().is_some());
        h.pause();
        h.reply(current, start + LIMIT);
        assert!(h.stalled().is_some());
        let next = h.check(start + LIMIT * 2, true).unwrap();
        h.reply(next, start + LIMIT * 2);
        assert_eq!(h.stalled(), None);
    }

    #[test]
    fn system_sleep_debugger_transitions_and_hidden_tabs_get_a_fresh_interval() {
        let mut h = Health::default();
        let start = Instant::now();
        h.check(start, true).unwrap();
        let awake = start + Duration::from_hours(5);
        let id = h.check(awake, true).unwrap();
        assert!(h.stalled().is_none());
        h.reply(id, awake);
        for i in 1..4 {
            h.check(awake + PERIOD * i, true).unwrap();
        }
        let id = h.check(awake + LIMIT, false).unwrap();
        assert!(h.stalled().is_none());
        h.pause();
        h.reply(id, awake + LIMIT);
        let shown = awake + LIMIT * 2;
        let next = h.check(shown, true).unwrap();
        assert_ne!(id, next);
        assert!(h.stalled().is_none());
    }

    #[test]
    fn background_responses_cannot_replace_the_first_live_check_after_wraparound() {
        let mut h = Health {
            serial: u32::MAX - 1,
            ..Health::default()
        };
        let start = Instant::now();
        assert_eq!(h.check(start, true).unwrap(), NonZeroU32::MAX);
        assert_eq!(h.check(start + PERIOD, true).unwrap().get(), 1);
        for i in 2..40 {
            let at = start + PERIOD * i;
            let id = h.check(at, true).unwrap();
            h.reply(id, at);
            assert!(h.stalled().is_none());
        }
    }
}
