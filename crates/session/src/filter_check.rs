//! The mobile check uses only counts from its own disposable HTTP server.
//! A missing control can never stand in for proof that an ad was blocked.
use crate::{LabError, Page, Session, storage::Storage};
use mellow_probe::Counters;

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum FilterOutcome {
    Waiting,
    Allowed,
    Blocked,
    DirectAllowed,
    RedirectAllowed,
    Unavailable,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Record)]
pub struct FilterReport {
    pub scripts: FilterOutcome,
    pub worker: FilterOutcome,
    pub cosmetic: bool,
}

impl FilterReport {
    fn read(c: Counters) -> Self {
        use FilterOutcome::*;
        let result = |control, via, direct, redirected| match (control, via, direct, redirected) {
            (1, 1, 1, 1) => Allowed,
            (1, 1, 0, 0) => Blocked,
            (1, 1, 1, 0) => DirectAllowed,
            (1, 1, 0, 1) => RedirectAllowed,
            _ => Invalid,
        };
        let (scripts, worker) = match (c.worker_result, c.page, c.ready) {
            (0, 0 | 1, 0 | 1) => (Waiting, Waiting),
            (1, 1, 1) => {
                let worker = match (c.worker_error, c.worker_done) {
                    (0, 1) => result(
                        c.worker_control,
                        c.worker_redirect,
                        c.worker_direct,
                        c.worker_redirected,
                    ),
                    (1, 0) if c.worker_direct == 0 && c.worker_redirected == 0 => Unavailable,
                    _ => Invalid,
                };
                (
                    result(c.control, c.redirect, c.direct, c.redirected),
                    worker,
                )
            }
            _ => (Invalid, Invalid),
        };
        Self {
            scripts,
            worker,
            cosmetic: c.cosmetic == 1,
        }
    }
}

#[uniffi::export]
impl Session {
    pub fn filter_page(&self) -> Result<Page, LabError> {
        if self.paired || !matches!(self.files.storage, Storage::Test) {
            return Err(LabError::Locked);
        }
        Ok(self.test_server()?.filter_page().into())
    }

    pub fn filter_report(&self, id: String) -> Option<FilterReport> {
        self.client.snapshot().model.as_ref()?;
        let c = self
            .probe
            .get()?
            .as_ref()?
            .filter_counters(id.parse().ok()?)?;
        Some(FilterReport::read(c))
    }
}

#[cfg(test)]
mod tests {
    use super::{FilterOutcome::*, *};

    #[test]
    fn only_a_disposable_session_can_offer_filter_checks() {
        let home = tempfile::tempdir().unwrap();
        let lab = Session::open(home.path().to_str().unwrap().into(), None).unwrap();
        let page = lab.filter_page().unwrap();
        assert!(page.url.ends_with("/filter"));
        assert_eq!(lab.filter_report(page.id.clone()).unwrap().scripts, Waiting);
        assert!(lab.filter_report(lab.page(false).unwrap().id).is_none());
        assert!(
            lab.create_isolated("Field".into())
                .unwrap()
                .filter_page()
                .is_err()
        );
        lab.lock().unwrap();
        assert!(lab.filter_report(page.id).is_none());
        assert!(lab.filter_page().is_err());
        let other = tempfile::tempdir().unwrap();
        let device = std::sync::Arc::new(crate::storage::tests::MemoryStore::default());
        let browser = Session::managed(other.path(), device).unwrap();
        assert!(browser.filter_page().is_err());
    }

    #[test]
    fn a_blank_worker_or_missing_redirect_never_counts_as_filtered() {
        let mut c = Counters {
            page: 1,
            control: 1,
            ready: 1,
            redirect: 1,
            ..Counters::default()
        };
        let observed = |c| {
            let r = FilterReport::read(c);
            (r.scripts, r.worker)
        };
        assert_eq!(observed(c), (Waiting, Waiting));
        c.worker_result = 1;
        assert_eq!(observed(c), (Blocked, Invalid));
        c.worker_error = 1;
        assert_eq!(observed(c), (Blocked, Unavailable));
        c.worker_direct = 1;
        assert_eq!(observed(c), (Blocked, Invalid));
        c.worker_done = 1;
        c.worker_error = 0;
        c.worker_control = 1;
        c.worker_redirect = 1;
        c.direct = 1;
        c.cosmetic = 1;
        assert_eq!(observed(c), (DirectAllowed, DirectAllowed));
        c.redirected = 1;
        c.worker_redirected = 1;
        assert_eq!(observed(c), (Allowed, Allowed));
        assert!(FilterReport::read(c).cosmetic);
        c.direct = 0;
        assert_eq!(observed(c), (RedirectAllowed, Allowed));
        c.worker_direct = 0;
        assert_eq!(observed(c), (RedirectAllowed, RedirectAllowed));
        c.redirected = 0;
        assert_eq!(observed(c), (Blocked, RedirectAllowed));
        c.worker_redirected = 0;
        assert_eq!(observed(c), (Blocked, Blocked));
        c.redirect = 0;
        c.worker_redirect = 0;
        assert_eq!(observed(c), (Invalid, Invalid));
        c.redirect = 1;
        c.worker_redirect = 1;
        c.control = 0;
        c.worker_control = 0;
        assert_eq!(observed(c), (Invalid, Invalid));
        c.page = 2;
        assert_eq!(observed(c), (Invalid, Invalid));
    }
}
