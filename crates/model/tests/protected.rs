use mellow_model::{Command, Conflict, HOME, Id, Model, Parent, Placement, ProtectedSpace};

fn reference() -> ProtectedSpace {
    ProtectedSpace {
        id: Id::new_v4(),
        epoch: Id::new_v4(),
        format: 1,
        salt: [37; 16],
        wrapped: "x".repeat(114),
    }
}

#[test]
fn the_ordinary_tree_cannot_select_or_target_a_protected_reference() {
    let mut m = Model::default();
    let a = reference();
    m.apply(Id::new_v4(), &Command::Protect(a.clone())).unwrap();
    m.validate().unwrap();
    assert!(m.children(Parent::Essentials).is_empty());
    assert_eq!(m.spaces.len(), 1);
    let unchanged = m.clone();
    for cmd in [
        Command::Protect(a.clone()),
        Command::NewSpace { id: a.id },
        Command::Folder {
            id: a.id,
            title: "One".into(),
            at: Placement::end(HOME),
        },
        Command::Open {
            id: Id::new_v4(),
            title: "One".into(),
            url: "https://site.test".into(),
            at: Placement::end(a.id),
        },
    ] {
        assert!(m.apply(Id::new_v4(), &cmd).is_err());
        assert_eq!(m, unchanged);
    }
    let b = ProtectedSpace {
        format: ProtectedSpace::VAULT,
        ..reference()
    };
    m.apply(Id::new_v4(), &Command::Protect(b.clone())).unwrap();
    assert_eq!(m.protected, [a, b]);
    assert!(m.nodes.is_empty());
    let restored: Model = serde_json::from_slice(&serde_json::to_vec(&m).unwrap()).unwrap();
    restored.validate().unwrap();
    assert_eq!(restored, m);
}

#[test]
fn reject_unknown_formats_and_duplicate_references_before_restore() {
    for entry in [
        ProtectedSpace {
            format: 3,
            ..reference()
        },
        ProtectedSpace {
            format: 0,
            ..reference()
        },
        ProtectedSpace {
            epoch: HOME,
            ..reference()
        },
        ProtectedSpace {
            id: HOME,
            ..reference()
        },
        ProtectedSpace {
            wrapped: "+".repeat(114),
            ..reference()
        },
        ProtectedSpace {
            wrapped: "x".repeat(257),
            ..reference()
        },
    ] {
        let mut view = Model::default();
        assert_eq!(
            view.apply(Id::new_v4(), &Command::Protect(entry.clone())),
            Err(Conflict::Invalid)
        );
        assert!(view.protected.is_empty());
        view.protected.push(entry);
        assert!(view.validate().is_err());
    }
    let a = reference();
    let view = Model {
        protected: vec![a.clone(), a],
        ..Default::default()
    };
    assert!(view.validate().is_err());
}
