//! When to ask a host for a list again. All times are Unix seconds.
use crate::catalog::HOURS;
use rand::Rng;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// A list on a metered network may get this old.
const METERED: i64 = 7 * DAY;
/// Lists that are due together start at different moments, so that a host or
/// a network does not see one fixed set of requests.
const SPREAD: i64 = HOUR / 2;
/// A list that lost most of its rules must do so again after this time.
pub(crate) const HOLD: i64 = DAY;

pub(crate) struct Timing {
    /// Age of the copy in use. None when there is none.
    pub at: Option<i64>,
    pub hours: u32,
    pub retry: Option<i64>,
    pub planned: Option<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Next {
    Now,
    /// Due. Choose a start with [`spread`] and save it, so that a short
    /// session still leads to a refresh in the next one.
    Plan,
    At(i64),
}

pub(crate) fn next(list: &Timing, now: i64, metered: bool) -> Next {
    let mut from = list.retry;
    if let Some(at) = list.at {
        // The clock was wrong when this was saved, or it is wrong now.
        let at = if at > now + DAY { 0 } else { at };
        let mut wait = i64::from(list.hours.clamp(*HOURS.start(), *HOURS.end())) * HOUR;
        if metered {
            wait = wait.max(METERED);
        }
        from = from.max(Some(at + wait));
    }
    match (from, list.planned) {
        (Some(from), _) if from > now => Next::At(from),
        // The first copy, or a retry, which was spread when it was set.
        (None, _) => Next::Now,
        _ if list.at.is_none() || list.retry.is_some() => Next::Now,
        (_, Some(start)) if start <= now => Next::Now,
        (_, Some(start)) if start <= now + SPREAD => Next::At(start),
        _ => Next::Plan,
    }
}

pub(crate) fn spread(now: i64) -> i64 {
    now + rand::thread_rng().gen_range(0..=SPREAD)
}

/// After 1, 4 and then every 12 hours.
pub(crate) fn retry(now: i64, failures: u32) -> i64 {
    let hours = match failures {
        0 | 1 => 1,
        2 => 4,
        _ => 12,
    };
    spread(now + hours * HOUR)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn list(age: i64) -> Timing {
        Timing {
            at: Some(NOW - age),
            hours: 120,
            retry: None,
            planned: None,
        }
    }

    #[test]
    fn a_list_waits_for_its_interval() {
        assert_eq!(next(&list(0), NOW, false), Next::At(NOW + 5 * DAY));
        assert_eq!(next(&list(5 * DAY - 1), NOW, false), Next::At(NOW + 1));
        assert_eq!(next(&list(5 * DAY), NOW, false), Next::Plan);
        // Whatever it asks for, between 8 hours and 14 days.
        let hourly = Timing {
            hours: 1,
            ..list(7 * HOUR)
        };
        assert_eq!(next(&hourly, NOW, false), Next::At(NOW + HOUR));
        let yearly = Timing {
            hours: 9000,
            ..list(14 * DAY)
        };
        assert_eq!(next(&yearly, NOW, false), Next::Plan);
        // Nothing to protect the owner with yet.
        let missing = Timing {
            at: None,
            ..list(0)
        };
        assert_eq!(next(&missing, NOW, true), Next::Now);
        // Saved while the clock was a year ahead.
        assert_eq!(next(&list(-365 * DAY), NOW, false), Next::Plan);
    }

    #[test]
    fn due_lists_start_at_different_moments() {
        let starts: std::collections::BTreeSet<_> = (0..50).map(|_| spread(NOW)).collect();
        assert!(starts.len() > 20);
        assert!(starts.iter().all(|at| (NOW..=NOW + SPREAD).contains(at)));
        let planned = |at| Timing {
            planned: Some(at),
            ..list(6 * DAY)
        };
        assert_eq!(next(&planned(NOW + 60), NOW, false), Next::At(NOW + 60));
        assert_eq!(next(&planned(NOW), NOW, false), Next::Now);
        // The browser was closed before the start came.
        assert_eq!(next(&planned(NOW - DAY), NOW, false), Next::Now);
        assert_eq!(next(&planned(NOW + DAY), NOW, false), Next::Plan);
    }

    #[test]
    fn a_metered_network_waits_a_week() {
        assert_eq!(next(&list(6 * DAY), NOW, true), Next::At(NOW + DAY));
        assert_eq!(next(&list(7 * DAY), NOW, true), Next::Plan);
        let slow = Timing {
            hours: 240,
            ..list(8 * DAY)
        };
        assert_eq!(next(&slow, NOW, true), Next::At(NOW + 2 * DAY));
        // A retry does not get around it.
        let failed = Timing {
            retry: Some(NOW - 1),
            ..list(6 * DAY)
        };
        assert_eq!(next(&failed, NOW, true), Next::At(NOW + DAY));
        assert_eq!(next(&failed, NOW, false), Next::Now);
    }

    #[test]
    fn failures_wait_longer_each_time() {
        for (failures, hours) in [(1, 1), (2, 4), (3, 12), (4, 12), (400, 12)] {
            let at = retry(NOW, failures);
            let from = NOW + hours * HOUR;
            assert!((from..=from + SPREAD).contains(&at), "{failures}");
            let failed = Timing {
                retry: Some(at),
                ..list(6 * DAY)
            };
            assert_eq!(next(&failed, NOW, false), Next::At(at));
            let missing = Timing { at: None, ..failed };
            assert_eq!(next(&missing, NOW, false), Next::At(at));
        }
    }
}
