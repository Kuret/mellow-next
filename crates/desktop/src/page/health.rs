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
    sent: Option<Instant>,
    document: bool,
    response: Watch,
    frame: Watch,
}

#[derive(Default)]
struct Watch {
    interval: Option<Interval>,
    stalled: Option<Instant>,
}

struct Interval {
    last_poll: Instant,
    last_alive: Instant,
}

impl Watch {
    fn observe(&mut self, now: Instant) {
        let w = self.interval.get_or_insert(Interval {
            last_poll: now,
            last_alive: now,
        });
        if now.duration_since(w.last_poll) > PERIOD * 2 {
            w.last_alive = now;
        }
        w.last_poll = now;
        if now.duration_since(w.last_alive) >= LIMIT {
            self.stalled.get_or_insert(now);
        }
    }
}

impl Health {
    pub(super) fn stalled(&self) -> Option<Instant> {
        self.frame.stalled.or(self.response.stalled)
    }

    pub(super) fn pause(&mut self) {
        // Keep any existing warning until the visible page actually replies.
        self.frame.interval = None;
        self.response.interval = None;
        self.sent = None;
    }

    // A live browser process can reply while a view still has no usable
    // image. Equally, a new frame does not prove a script thread is alive.
    pub(super) fn need_frame(&mut self, now: Instant, waiting: bool) {
        if waiting {
            self.frame.observe(now);
        } else {
            self.frame = Watch::default();
        }
    }

    pub(super) fn check(&mut self, now: Instant, document: bool) -> Option<NonZeroU32> {
        if self.document != document {
            self.response.interval = None;
            self.sent = None;
            self.document = document;
        }
        self.response.observe(now);
        if self.sent.is_some_and(|at| now.duration_since(at) < PERIOD) {
            return None;
        }
        self.serial = self.serial.wrapping_add(1).max(1);
        self.sent = Some(now);
        NonZeroU32::new(self.serial)
    }

    pub(super) fn reply(&mut self, id: NonZeroU32, now: Instant) {
        if id.get() == self.serial
            && let Some(w) = &mut self.response.interval
            && self
                .sent
                .is_some_and(|at| now.duration_since(at) < PERIOD * 2)
        {
            w.last_alive = now;
            self.response.stalled = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_first_frame_recovers_even_after_the_old_startup_deadline() {
        let mut h = Health::default();
        let start = Instant::now();
        for i in 0..=17 {
            let at = start + PERIOD * i;
            h.need_frame(at, true);
            assert_eq!(h.stalled(), (at >= start + LIMIT).then_some(start + LIMIT));
        }
        h.pause();
        let shown = start + Duration::from_hours(3);
        h.need_frame(shown, true);
        assert_eq!(h.stalled(), Some(start + LIMIT));
        h.need_frame(shown, false);
        assert_eq!(h.stalled(), None);
        assert_eq!(h.check(shown, true).unwrap().get(), 1);
    }

    #[test]
    fn sleep_occlusion_and_prompts_do_not_consume_the_startup_interval() {
        let mut h = Health::default();
        let start = Instant::now();
        for i in 0..12 {
            let at = start + LIMIT * i;
            match i % 3 {
                0 => h.pause(),
                1 => h.need_frame(at, false),
                _ => continue,
            }
            for j in 0..4 {
                h.need_frame(at + PERIOD * j, true);
                assert_eq!(h.stalled(), None);
            }
        }
    }

    #[test]
    fn a_browser_reply_cannot_mask_a_missing_frame_or_vice_versa() {
        let mut h = Health::default();
        let start = Instant::now();
        for i in 0..=4 {
            let at = start + PERIOD * i;
            h.need_frame(at, true);
            let id = h.check(at, false).unwrap();
            h.reply(id, at);
        }
        assert_eq!(h.stalled(), Some(start + LIMIT));
        h.need_frame(start + LIMIT, false);
        assert_eq!(h.stalled(), None);
        for i in 5..=8 {
            let at = start + PERIOD * i;
            h.check(at, false).unwrap();
            h.need_frame(at, false);
        }
        assert_eq!(h.stalled(), Some(start + 2 * LIMIT));
    }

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
