//! A redirected submission and a subsequent ordinary link in an unpaired test tab.
//! The caller supplies the displayed state. Only the model supplies the shared address.
use crate::{LabError, Page, Session, Visit, storage::Storage};
use mellow_probe::FormResult;

#[derive(Clone, Copy, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum FormStatus {
    Loading,
    Submitting,
    Reviewing,
    Following,
    History,
    ForwardUnconfirmed,
    Passed,
    SharedResult,
    Invalid,
}

#[uniffi::export]
impl Session {
    pub fn form_page(&self) -> Result<Page, LabError> {
        if self.paired || !matches!(self.files.storage, Storage::Test) {
            return Err(LabError::Locked);
        }
        Ok(self.test_server()?.form_page().into())
    }

    pub fn form_progress(
        &self,
        id: String,
        initial: Visit,
        visible: String,
        shareable: bool,
    ) -> FormStatus {
        let Some(server) = self.probe.get().and_then(Option::as_ref) else {
            return FormStatus::Invalid;
        };
        let Ok(id) = id.parse() else {
            return FormStatus::Invalid;
        };
        let Some(now) = self.current_visit(initial.id) else {
            return FormStatus::Invalid;
        };
        let changed = if now.navigation_id == initial.navigation_id && now.url == initial.url {
            None
        } else if let Ok(revision) = now.navigation_id.parse() {
            Some(revision)
        } else {
            return FormStatus::Invalid;
        };
        match server.sample_form(id, &visible, shareable, &now.url, changed) {
            FormResult::Loading => FormStatus::Loading,
            FormResult::Submitting => FormStatus::Submitting,
            FormResult::Reviewing => FormStatus::Reviewing,
            FormResult::Following => FormStatus::Following,
            FormResult::History => FormStatus::History,
            FormResult::ForwardUnconfirmed => FormStatus::ForwardUnconfirmed,
            FormResult::Passed => FormStatus::Passed,
            FormResult::SharedResult => FormStatus::SharedResult,
            FormResult::Invalid => FormStatus::Invalid,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_disposable_session_can_offer_form_checks() {
        let home = tempfile::tempdir().unwrap();
        let session = Session::open(home.path().to_str().unwrap().into(), None).unwrap();
        let page = session.form_page().unwrap();
        let current = session
            .open_url(session.sidebar().space_id, page.url.clone())
            .unwrap();
        assert_eq!(
            session.form_progress(page.id.clone(), current.clone(), page.url.clone(), true),
            FormStatus::Loading
        );
        assert_eq!(
            session.form_progress(
                session.filter_page().unwrap().id,
                current.clone(),
                page.url.clone(),
                true
            ),
            FormStatus::Invalid
        );
        assert!(
            session
                .create_isolated("Field".into())
                .unwrap()
                .form_page()
                .is_err()
        );
        session.lock().unwrap();
        assert_eq!(
            session.form_progress(page.id, current, page.url, true),
            FormStatus::Invalid
        );
        assert!(session.form_page().is_err());
        let other = tempfile::tempdir().unwrap();
        let device = std::sync::Arc::new(crate::storage::tests::MemoryStore::default());
        let browser = Session::managed(other.path(), device).unwrap();
        assert!(browser.form_page().is_err());
    }

    #[test]
    fn a_reverted_leak_changes_the_navigation_revision() {
        let home = tempfile::tempdir().unwrap();
        let session = Session::open(home.path().to_str().unwrap().into(), None).unwrap();
        let page = session.form_page().unwrap();
        let initial = session
            .open_url(session.sidebar().space_id, page.url.clone())
            .unwrap();
        let private = page.url.replace("/entry", "/receipt");
        let next = session
            .navigate(initial.id.clone(), initial.navigation_id.clone(), private)
            .unwrap();
        session
            .navigate(next.id, next.navigation_id, page.url.clone())
            .unwrap();
        assert_eq!(
            session.form_progress(page.id, initial, page.url, true),
            FormStatus::SharedResult
        );
    }
}
