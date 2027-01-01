use super::*;
use crate::{
    protected::tests::{new_space, unlock},
    storage::tests::MemoryStore,
};
use tempfile::tempdir;

#[test]
fn password_edits_need_a_managed_profile_and_current_revisions() {
    let dir = tempdir().unwrap();
    let plain = Session::desktop(dir.path(), None).unwrap();
    assert!(plain.add_password_account(None).is_err());
    assert!(plain.set_password_suggestions(true).is_err());
    assert!(
        plain
            .set_password_access("", HOME, PasswordAccess::All)
            .is_err()
    );
    assert!(
        plain
            .set_password_save_excluded("", "https://site.test/", true)
            .is_err()
    );
    assert!(plain.password_settings("").is_err());
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let root = Session::managed(dir.path(), store.clone()).unwrap();
    let id = root.add_password_account(Some("Work".into())).unwrap();
    let first = root.password_settings("").unwrap();
    assert_eq!(first.access, PasswordAccess::All);
    assert_eq!(first.allowed, [id]);
    assert!(!first.accounts[0].confirmed && !first.suggest_saves);
    let revision = first.accounts[0].revision;
    let before = root.password_revision();
    root.confirm_password_account(id, revision).unwrap();
    assert_ne!(root.password_revision(), before);
    root.set_password_suggestions(true).unwrap();
    drop(root);
    let root = Session::managed(dir.path(), store).unwrap();
    let restored = root.password_settings("").unwrap();
    assert!(restored.accounts[0].confirmed && restored.suggest_saves);
    root.rename_password_account(id, revision, Some("Team".into()))
        .unwrap();
    assert!(!root.password_settings("").unwrap().accounts[0].confirmed);
    assert!(root.confirm_password_account(id, revision).is_err());
    assert!(root.remove_password_account(id, revision).is_err());
    let second = root.create_space("Other".into()).unwrap();
    root.set_password_access(&second, HOME, PasswordAccess::Off)
        .unwrap();
    assert!(
        root.set_password_access(&second, HOME, PasswordAccess::All)
            .is_err()
    );
    assert!(root.password_settings(&second).unwrap().allowed.is_empty());
    assert_eq!(root.password_settings("").unwrap().allowed, [id]);
    let before = root.password_settings("").unwrap();
    root.lock().unwrap();
    assert!(root.password_settings("").is_err());
    assert!(root.add_password_account(None).is_err());
    root.unlock().unwrap();
    assert!(root.password_settings("").unwrap() != before);
    let revision = root.password_settings("").unwrap().accounts[0].revision;
    root.remove_password_account(id, revision).unwrap();
    assert!(root.password_settings("").unwrap().accounts.is_empty());
}

#[test]
fn private_permissions_never_copy_selectors_or_site_exclusions_across_streams() {
    let dir = tempdir().unwrap();
    let root = Session::managed(dir.path(), Arc::new(MemoryStore::default())).unwrap();
    let id = root
        .add_password_account(Some("SyntheticSelector".into()))
        .unwrap();
    let revision = root.password_settings("").unwrap().accounts[0].revision;
    let other = root.add_password_account(None).unwrap();
    let directory = root.password_settings("").unwrap();
    assert!(!directory.allowed.contains(&other));
    let unnamed = directory.accounts.iter().find(|a| a.id == other).unwrap();
    assert!(
        root.confirm_password_account(other, unnamed.revision)
            .is_err()
    );
    let isolated = root.create_isolated("Separate".into()).unwrap();
    let protected = new_space(&root);
    let url = "https://child.private-site.test:8443/path-secret?canary";
    for child in [&protected, &isolated] {
        let partition = child.partition_id().unwrap();
        assert!(root.password_settings(&partition).is_err());
        assert_eq!(
            child.password_settings(&partition).unwrap().access,
            PasswordAccess::Off
        );
        assert!(child.password_settings("").unwrap().allowed.is_empty());
        assert!(child.add_password_account(None).is_err());
        assert!(child.remove_password_account(id, revision).is_err());
        child
            .set_password_access(&partition, HOME, PasswordAccess::Only([id].into()))
            .unwrap();
        child.confirm_password_account(id, revision).unwrap();
        child
            .set_password_save_excluded(&partition, url, true)
            .unwrap();
        let settings = child.password_settings("").unwrap();
        assert_eq!(settings.allowed, [id]);
        assert_eq!(settings.exclusions, ["private-site.test"]);
        assert!(settings.accounts.iter().any(|a| a.id == id && a.confirmed));
        let raw = serde_json::to_string(child.client.snapshot().model.as_ref().unwrap()).unwrap();
        assert!(raw.contains("private-site.test") && !raw.contains("SyntheticSelector"));
        assert!(!raw.contains("path-secret") && !raw.contains(&other.to_string()));
    }
    let raw = serde_json::to_string(root.client.snapshot().model.as_ref().unwrap()).unwrap();
    assert!(!raw.contains("private-site.test") && raw.contains("SyntheticSelector"));
    let partition = protected.partition_id().unwrap();
    root.lock_protected_spaces().unwrap();
    assert!(protected.password_settings("").is_err());
    assert!(
        protected
            .set_password_save_excluded("", url, false)
            .is_err()
    );
    drop(protected);
    let reopened = unlock(&root, &partition).unwrap();
    assert_eq!(reopened.password_settings("").unwrap().allowed, [id]);
    root.remove_password_account(id, revision).unwrap();
    for child in [&isolated, &reopened] {
        assert!(child.password_settings("").unwrap().allowed.is_empty());
    }
    drop(root);
    assert!(isolated.password_settings("").is_err());
    assert!(reopened.password_settings("").is_err());
}

#[test]
fn mobile_password_offers_never_override_a_space_or_disclose_selectors() {
    use PasswordReason::*;
    use PasswordState::*;
    let dir = tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let root = Arc::new(Session::managed(dir.path(), store.clone()).unwrap());
    let phone = MobilePasswords::new(root.clone());
    let expect = |state, reason| {
        assert_eq!(
            phone.policy(String::new()),
            PasswordPolicy { state, reason }
        )
    };
    expect(Eligible, Unconfigured);
    let initial = phone.revision(String::new());
    root.create_space("Other".into()).unwrap();
    assert_eq!(phone.revision(String::new()), initial);
    assert_eq!(phone.policy(Id::new_v4().to_string()).reason, Unavailable);
    let account = root
        .add_password_account(Some("SyntheticMobileSelector".into()))
        .unwrap();
    expect(Eligible, All);
    let configured = phone.revision(String::new());
    assert_ne!(configured, initial);
    let before = root.client.snapshot().model.clone().unwrap();
    phone.set_offers_enabled(false).unwrap();
    expect(Off, Device);
    phone.set_offers_enabled(true).unwrap();
    assert_eq!(root.client.snapshot().model.as_ref(), Some(&before));
    assert_ne!(phone.revision(String::new()), configured);
    root.set_password_access("", HOME, PasswordAccess::Only([account].into()))
        .unwrap();
    expect(Restricted, Subset);
    phone.set_offers_enabled(false).unwrap();
    phone.set_offers_enabled(true).unwrap();
    expect(Restricted, Subset);
    let rev = root.password_settings("").unwrap().revision;
    root.set_password_access("", rev, PasswordAccess::Off)
        .unwrap();
    expect(Off, Disabled);
    let child = root.create_isolated("Separate".into()).unwrap();
    let separate = MobilePasswords::new(child.clone());
    assert_eq!(separate.policy(String::new()).reason, Private);
    child
        .set_password_access("", HOME, PasswordAccess::All)
        .unwrap();
    assert_eq!(separate.policy(String::new()).state, Restricted);
    phone.set_offers_enabled(false).unwrap();
    assert!(!separate.offers_enabled());
    root.lock().unwrap();
    expect(Off, Locked);
    assert!(phone.set_offers_enabled(true).is_err());
    drop((phone, root, child, separate));
    let reopened = Arc::new(Session::managed(dir.path(), store).unwrap());
    assert!(!MobilePasswords::new(reopened).offers_enabled());
}
