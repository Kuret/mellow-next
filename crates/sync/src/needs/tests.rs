use super::*;
use crate::{
    Binding, Client, Connection, Profile, Replica,
    link::{Inviting, Joining},
};
use mellow_model::{Command, FilterEdit, HOME, Id, Placement};
use mellow_relay::{Log, router};
use mellow_wire::{Stop, Stream, checkpoint::INTERVAL};
use rusqlite::{Connection as Db, OptionalExtension, params};
use std::{path::Path, time::Duration};
use tokio::{net::TcpListener, time::timeout};

fn off(model: &Model) -> Command {
    Command::Filter(FilterEdit::Enabled {
        prior: model.filters.enabled.revision,
        on: false,
    })
}

#[test]
fn only_a_model_with_settings_changes_its_saved_form() {
    let mut model = Model::default();
    let plain = serde_json::to_vec(&model).unwrap();
    let form = |model: &Model| serde_json::to_vec(&Form::new(model, model)).unwrap();
    assert_eq!(form(&model), plain);
    let apply = |model: &mut Model, command| {
        let op = Id::new_v4();
        model.apply(op, &command).unwrap();
        op
    };
    let space = |prior, on| {
        Command::Filter(FilterEdit::Space {
            id: HOME,
            prior,
            on,
        })
    };
    let prior = apply(&mut model, space(HOME, Some(false)));
    assert!(of(&model) == [FILTERS] && kept(&model, &model));
    assert!(!kept(&model, &Model::default()) && kept(&Model::default(), &model));
    // A cleared choice still has a revision that later edits refer to.
    apply(&mut model, space(prior, None));
    let text = String::from_utf8(form(&model)).unwrap();
    assert!(text.starts_with(r#"{"needs":["filters"],"saved":{"#));
    // This is all that an earlier build tries.
    assert!(serde_json::from_str::<Model>(&text).is_err());
}

#[test]
fn a_local_copy_with_an_unknown_need_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replica.sqlite");
    let binding = Binding {
        device: Id::new_v4(),
        stream: Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        },
    };
    let key = Key::generate();
    let open = || Replica::open(&path, binding, Key::decode(&key.encode()).unwrap());
    let mut replica = open().unwrap();
    replica.local(off(&Model::default())).unwrap();
    replica.checkpoint().unwrap();
    drop(replica);
    assert!(!open().unwrap().view().unwrap().filters.enabled.value);
    let later = serde_json::json!({"needs": ["filters", "later"], "saved": {"new": []}});
    let sealed = key
        .seal(("base", mellow_wire::VERSION, binding, 0u64), &later)
        .unwrap();
    Db::open(&path)
        .unwrap()
        .execute("UPDATE checkpoint SET sealed=?", [&sealed])
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    for _ in 0..2 {
        let error = open().err().unwrap();
        assert_eq!(error.downcast_ref(), Some(&NeedsUpdate));
        assert!(std::fs::read(&path).unwrap() == before);
    }
}

async fn until(client: &Client, test: impl Fn(&crate::Snapshot) -> bool) {
    let mut changes = client.subscribe();
    if timeout(Duration::from_secs(12), changes.wait_for(|s| test(s)))
        .await
        .is_err()
    {
        let now = client.snapshot();
        panic!("Timed out at {:?}, {}", now.connection, now.applied);
    }
}

fn start(dir: &Path, joining: &Joining) -> (Client, Profile) {
    let profile = joining.finish().unwrap();
    let path = dir.join(profile.binding.device.to_string());
    let client = Client::start_borrowed(&path, &profile, false).unwrap();
    client
        .enable_personal(&profile, Some(joining.history().unwrap()))
        .unwrap();
    client.set_online(true);
    (client, profile)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shared_copy_with_an_unknown_need_waits_for_an_update() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("relay.sqlite");
    let mut relay = Log::create(&file).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("ws://{}/v1/live", listener.local_addr().unwrap());
    let code = relay.first_device(&endpoint, false).unwrap().encode();
    tokio::spawn(async move { axum::serve(listener, router(relay)).await });
    let mut setup = Joining::new(&code).unwrap();
    setup.advance().await.unwrap();
    setup.advance().await.unwrap();
    let (owner, account) = start(dir.path(), &setup);
    until(&owner, |s| s.connection == Connection::Connected).await;
    owner
        .edit_batch(|model, add| {
            add(off(model));
            for _ in 0..INTERVAL / 2 {
                let id = Id::new_v4();
                add(Command::Open {
                    id,
                    at: Placement::end(HOME),
                    title: "Control".into(),
                    url: "https://control.test/".into(),
                });
                add(Command::close(id));
            }
            Ok(())
        })
        .unwrap();
    until(&owner, |s| s.applied > INTERVAL && s.pending == 0).await;
    let db = Db::open(&file).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let scope = account.binding.stream.scope.to_string();
    let saved = || {
        db.query_row(
            "SELECT sealed FROM join_checkpoint WHERE scope=?",
            [&scope],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()
        .unwrap()
    };
    timeout(Duration::from_secs(12), async {
        while saved().is_none() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    let current = saved().unwrap();
    // The same copy, as a later build would write it with one more need.
    let later = {
        let replica = owner.shared.db.lock().unwrap();
        let keys = owner.shared.account.get().unwrap().history();
        replica.reseal_for_test(&keys, &serde_json::json!({"needs": ["later"], "saved": 1}))
    };
    db.execute(
        "UPDATE join_checkpoint SET sealed=? WHERE scope=?",
        params![later.as_bytes(), scope],
    )
    .unwrap();
    let mut invite = Inviting::new(&account).unwrap();
    invite.advance(&account).await.unwrap();
    let mut next = Joining::new(invite.share().unwrap()).unwrap();
    next.advance().await.unwrap();
    invite.advance(&account).await.unwrap();
    let grant = owner.approval_keys().await.unwrap();
    invite
        .approve_with_history(&account, next.digits().unwrap(), &grant)
        .await
        .unwrap();
    next.advance().await.unwrap();
    next.advance().await.unwrap();
    invite.advance(&account).await.unwrap();
    let (device, _) = start(dir.path(), &next);
    until(&device, |s| {
        s.connection == Connection::Paused(Stop::Unsupported)
    })
    .await;
    assert_eq!(device.snapshot().received, 0);
    assert_eq!(*device.snapshot().model.clone().unwrap(), Model::default());
    // A build that knows every need adopts the copy and has the setting.
    db.execute(
        "UPDATE join_checkpoint SET sealed=? WHERE scope=?",
        params![current, scope],
    )
    .unwrap();
    device.set_online(false);
    until(&device, |s| s.connection == Connection::Offline).await;
    device.set_online(true);
    let head = owner.snapshot().applied;
    until(&device, |s| s.applied == head).await;
    assert_eq!(device.snapshot().model, owner.snapshot().model);
    assert!(
        !device
            .snapshot()
            .model
            .clone()
            .unwrap()
            .filters
            .enabled
            .value
    );
}

#[test]
fn password_tombstones_and_private_policy_each_require_an_aware_reader() {
    use mellow_model::{PasswordAccess, PasswordEdit, PasswordSelector};
    let mut model = Model::default();
    let id = Id::new_v4();
    let rev = Id::new_v4();
    for (op, prior, selector) in [
        (rev, None, Some(PasswordSelector { name: None })),
        (Id::new_v4(), Some(rev), None),
    ] {
        model
            .apply(
                op,
                &Command::Password(PasswordEdit::Account {
                    id,
                    prior,
                    selector,
                }),
            )
            .unwrap();
        assert_eq!(of(&model), [PASSWORDS]);
        assert!(!kept(&model, &Model::default()));
    }
    let mut child = Model::default();
    child
        .apply(
            Id::new_v4(),
            &Command::Password(PasswordEdit::Access {
                space: HOME,
                prior: HOME,
                access: PasswordAccess::Only([id].into()),
            }),
        )
        .unwrap();
    assert_eq!(of(&child), [PASSWORDS]);
    child.apply(Id::new_v4(), &off(&child)).unwrap();
    assert_eq!(of(&child), [FILTERS, PASSWORDS]);
    for saved in [model, child] {
        let key = Key::generate();
        let data = key.seal("test", &Form::new(&saved, &saved)).unwrap();
        assert!(key.open::<Model>("test", &data).is_err());
        assert_eq!(open::<Model>(&key, "test", &data).unwrap(), saved);
    }
}
