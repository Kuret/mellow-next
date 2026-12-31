//! Expected receipts from the same-origin storage probe. Both helper
//! processes and native WebKit report only these counts, never site data.
use mellow_host::OpeningStatus;
use mellow_probe::Counters;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Visit {
    Fresh,
    Reloaded,
    Sibling,
    Reopened,
}

impl Visit {
    /// Report only the last observable step. Never copy page data or
    /// profile paths into a diagnostic that may be shared for support.
    pub(crate) fn timeout(self, c: Counters, opening: Option<OpeningStatus>) -> &'static str {
        let reload = matches!(self, Self::Reloaded);
        if c.page == 0 {
            return match opening {
                Some(OpeningStatus::Queued) => "tab still queued",
                Some(OpeningStatus::WaitingForHelper) => "waiting for the page helper",
                Some(OpeningStatus::Prepared) => "page request still queued",
                Some(OpeningStatus::Dispatched) | None => "no request for the test page",
            };
        }
        if reload && c.page == 1 {
            return "no reload request";
        }
        if c.control == 0 {
            return "no request for the test script";
        }
        let prior = u32::from(reload);
        if c.stored > prior {
            "no response after saving site data"
        } else if c.fresh + c.restored > prior {
            "site data write unconfirmed"
        } else {
            "site data read unconfirmed"
        }
    }

    pub(crate) fn observed(self, c: Counters) -> Result<bool, &'static str> {
        let (fresh, restored, reused, session) = match self {
            Self::Fresh => (1, 0, 0, 0),
            Self::Reloaded => (1, 1, 1, 1),
            Self::Sibling => (0, 1, 0, 1),
            Self::Reopened => (0, 1, 0, 0),
        };
        if c.leaks != 0 {
            return Err("data crossed Spaces");
        }
        if c.ready < fresh + restored {
            return Ok(false);
        }
        if c.reused_session != session {
            return Err(if session == 0 {
                "session cookie survived"
            } else {
                "missing session cookie"
            });
        }
        if (c.ready, c.stored, c.fresh, c.restored, c.reused_tab)
            != (fresh + restored, fresh + restored, fresh, restored, reused)
        {
            return Err("unexpected site data");
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_the_last_storage_step_without_counting_a_prior_visit() {
        let mut c = Counters::default();
        for (opening, reason) in [
            (OpeningStatus::Queued, "tab still queued"),
            (
                OpeningStatus::WaitingForHelper,
                "waiting for the page helper",
            ),
            (OpeningStatus::Prepared, "page request still queued"),
            (OpeningStatus::Dispatched, "no request for the test page"),
        ] {
            assert_eq!(Visit::Reopened.timeout(c, Some(opening)), reason);
        }
        c.page = 1;
        assert_eq!(
            Visit::Sibling.timeout(c, None),
            "no request for the test script"
        );
        c.control = 1;
        assert_eq!(Visit::Fresh.timeout(c, None), "site data read unconfirmed");
        c.fresh = 1;
        assert_eq!(Visit::Fresh.timeout(c, None), "site data write unconfirmed");
        c.stored = 1;
        assert_eq!(
            Visit::Fresh.timeout(c, None),
            "no response after saving site data"
        );
        c.ready = 1;
        assert_eq!(Visit::Reloaded.timeout(c, None), "no reload request");
        c.page = 2;
        assert_eq!(
            Visit::Reloaded.timeout(c, None),
            "site data read unconfirmed"
        );
        c.restored = 1;
        assert_eq!(
            Visit::Reloaded.timeout(c, None),
            "site data write unconfirmed"
        );
        c.stored = 2;
        assert_eq!(
            Visit::Reloaded.timeout(c, None),
            "no response after saving site data"
        );
    }

    #[test]
    fn require_storage_evidence_in_the_right_tab() {
        let mut c = Counters::default();
        assert_eq!(Visit::Fresh.observed(c), Ok(false));
        c.ready = 1;
        c.fresh = 1;
        assert!(Visit::Fresh.observed(c).is_err());
        c.stored = 1;
        assert_eq!(Visit::Fresh.observed(c), Ok(true));
        assert!(Visit::Sibling.observed(c).is_err());
        c.fresh = 0;
        c.restored = 1;
        assert!(Visit::Sibling.observed(c).is_err());
        assert_eq!(Visit::Reopened.observed(c), Ok(true));
        c.reused_session = 1;
        assert!(Visit::Reopened.observed(c).is_err());
        assert_eq!(Visit::Sibling.observed(c), Ok(true));
        c.reused_tab = 1;
        assert!(Visit::Sibling.observed(c).is_err());
        c.ready += 1;
        c.stored += 1;
        c.fresh += 1;
        assert_eq!(Visit::Reloaded.observed(c), Ok(true));
        c.leaks = 1;
        assert_eq!(Visit::Reloaded.observed(c), Err("data crossed Spaces"));
    }
}
