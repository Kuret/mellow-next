use mellow_model::*;

fn apply(model: &mut Model, edit: PasswordEdit) -> Result<Id, Conflict> {
    let rev = Id::new_v4();
    model.apply(rev, &Command::Password(edit))?;
    Ok(rev)
}

fn account(id: Id, prior: Option<Id>, name: &str) -> PasswordEdit {
    PasswordEdit::Account {
        id,
        prior,
        selector: Some(PasswordSelector {
            name: Some(name.into()),
        }),
    }
}

#[test]
fn password_accounts_are_bounded_unambiguous_and_never_resurrected() {
    let mut model = Model::default();
    let id = Id::new_v4();
    let add = account(id, None, &"é".repeat(120));
    let first = apply(&mut model, add.clone()).unwrap();
    let rename = account(id, Some(first), "Work");
    let second = apply(&mut model, rename.clone()).unwrap();
    let before = model.clone();
    for invalid in ["work", " ", " Control", "a\u{202e}b", &"é".repeat(121)] {
        assert!(apply(&mut model, account(Id::new_v4(), None, invalid)).is_err());
    }
    assert_eq!(apply(&mut model, rename), Err(Conflict::Stale));
    assert_eq!(before, model);
    for n in 1..8 {
        apply(&mut model, account(Id::new_v4(), None, &n.to_string())).unwrap();
    }
    assert!(apply(&mut model, account(Id::new_v4(), None, "more")).is_err());
    let deleted = apply(
        &mut model,
        PasswordEdit::Account {
            id,
            prior: Some(second),
            selector: None,
        },
    )
    .unwrap();
    assert!(apply(&mut model, add).is_err());
    assert!(apply(&mut model, account(id, Some(deleted), "Reused")).is_err());
    apply(&mut model, account(Id::new_v4(), None, "more")).unwrap();
    model.validate().unwrap();
    assert!(model.password_accounts[&id].value.is_none());
}

#[test]
fn password_access_is_one_revision_even_for_an_allowlist() {
    let mut model = Model::default();
    let access = |ids| PasswordEdit::Access {
        space: HOME,
        prior: HOME,
        access: PasswordAccess::Only(ids),
    };
    let allowed: std::collections::BTreeSet<_> = [Id::new_v4()].into();
    apply(&mut model, access(allowed.clone())).unwrap();
    assert_eq!(
        apply(&mut model, access([Id::new_v4()].into())),
        Err(Conflict::Stale)
    );
    assert_eq!(
        model.spaces[&HOME].passwords.access.value,
        Some(PasswordAccess::Only(allowed))
    );
    let mut other = Model::default();
    assert!(apply(&mut other, access((0..9).map(|_| Id::new_v4()).collect())).is_err());
    apply(&mut other, access(Default::default())).unwrap();
    assert_eq!(
        other.spaces[&HOME].passwords.access.value,
        Some(PasswordAccess::Off)
    );
    let old = include_str!("data/pre-filters.json").trim_end();
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<Model>(old).unwrap()).unwrap(),
        old
    );
}

#[test]
fn password_exclusions_validate_the_site_and_preserve_cleared_revisions() {
    let mut model = Model::default();
    let exclude = |site: &str, prior, excluded| PasswordEdit::Exclusion {
        space: HOME,
        site: site.into(),
        prior,
        excluded,
    };
    for bad in [
        "Bad.test",
        "https://site.test/path",
        "127.0.0.1",
        "localhost",
        "=x?y",
    ] {
        assert!(apply(&mut model, exclude(bad, None, true)).is_err());
    }
    let first = apply(&mut model, exclude("=localhost", None, true)).unwrap();
    for n in 1..500 {
        apply(&mut model, exclude(&format!("site{n}.test"), None, true)).unwrap();
    }
    assert!(apply(&mut model, exclude("more.test", None, true)).is_err());
    apply(&mut model, exclude("=localhost", Some(first), false)).unwrap();
    assert_eq!(
        apply(&mut model, exclude("=localhost", None, true)),
        Err(Conflict::Stale)
    );
    apply(&mut model, exclude("more.test", None, true)).unwrap();
    model.validate().unwrap();
    let mut invalid = model.clone();
    invalid
        .spaces
        .get_mut(&HOME)
        .unwrap()
        .passwords
        .exclusions
        .get_mut("=localhost")
        .unwrap()
        .value = true;
    assert!(invalid.validate().is_err());
    assert_eq!(
        serde_json::from_slice::<Model>(&serde_json::to_vec(&model).unwrap()).unwrap(),
        model
    );
}
