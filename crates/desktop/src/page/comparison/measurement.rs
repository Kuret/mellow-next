use mellow_host::compare::{Probe, Replay, Reply, Viewport};
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

// Let layout settle after a resize. A missing reply (e.g. a navigation
// raced the query) must neither flood the page nor hold up linked input.
const SETTLE: Duration = Duration::from_millis(80);
const RETRY: Duration = Duration::from_secs(1);

pub(super) struct Measurement {
    id: Option<NonZeroU32>,
    due: Instant,
    remaining: u8,
    pub(super) size: Option<Viewport>,
}

impl Measurement {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            id: None,
            due: now + SETTLE,
            remaining: 3,
            size: None,
        }
    }

    pub(super) fn query(&mut self, now: Instant, replay: &mut Replay) -> Option<Probe> {
        if self.size.is_some() || self.remaining == 0 || now < self.due {
            return None;
        }
        let query = replay.viewport()?;
        self.id = Some(query.id);
        self.due = now + RETRY;
        self.remaining -= 1;
        Some(query)
    }

    pub(super) fn accept(&mut self, reply: &Reply) -> bool {
        if self.id != Some(reply.id()) {
            return false;
        }
        self.id = None;
        if let Reply::Viewport { viewport, .. } = reply {
            self.size = Some(*viewport);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_host::compare::Reason;

    #[test]
    fn only_a_current_size_can_relabel_a_pane() {
        let start = Instant::now();
        let mut r = Replay::new(2, 1).unwrap();
        let mut m = Measurement::new(start);
        assert!(m.query(start, &mut r).is_none());
        let before = m.query(start + SETTLE, &mut r).unwrap();
        let size = Viewport {
            width: 576.try_into().unwrap(),
            height: 368.try_into().unwrap(),
        };
        let report = |probe: Probe| Reply::Viewport {
            id: probe.id,
            viewport: size,
        };
        m = Measurement::new(start + SETTLE);
        let after = m.query(start + SETTLE * 2, &mut r).unwrap();
        assert!(!m.accept(&report(before)));
        assert!(m.size.is_none());
        assert!(m.accept(&report(after)));
        assert_eq!(m.size, Some(size));
        assert!(m.query(start + RETRY * 3, &mut r).is_none());
    }

    #[test]
    fn a_busy_page_gets_only_two_retries_until_the_next_layout() {
        let start = Instant::now();
        let mut r = Replay::new(2, 1).unwrap();
        let mut m = Measurement::new(start);
        let first = m.query(start + SETTLE, &mut r).unwrap();
        assert!(m.accept(&Reply::stopped(first.id, Reason::Page)));
        assert!(m.query(start + SETTLE * 2, &mut r).is_none());
        for attempt in 1..=2 {
            assert!(m.query(start + SETTLE + RETRY * attempt, &mut r).is_some());
        }
        assert!(m.query(start + RETRY * 5, &mut r).is_none());
        assert!(m.size.is_none());
    }
}
