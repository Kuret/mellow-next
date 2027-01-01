//! The real client of an earlier build on the other end of a real relay.
//! Run `crates/session/tests/previous/test.sh`.
use super::*;
use checkpoint::stored;
use mellow_model::{FilterEdit, RuleLine};
use mellow_wire::checkpoint::INTERVAL;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command as Process, Stdio},
    sync::mpsc::{Receiver, channel},
};

const PAUSED: &str = "Paused(Unsupported)";

struct Earlier {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Earlier {
    fn start(db: &Path, joining: &Path) -> Self {
        let client = std::env::var_os("MELLOW_PREVIOUS_CLIENT").expect("Use test.sh");
        let mut child = Process::new(client)
            .arg("sync")
            .args([db, joining])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (send, lines) = channel();
        let output = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let _ = send.send(line);
            }
        });
        let stdin = child.stdin.take();
        Self {
            child,
            stdin,
            lines,
        }
    }

    /// The number of applied edits once it reports this state.
    fn wait(&self, state: &str, pending: usize, ready: impl Fn(u64) -> bool) -> u64 {
        let mut last = String::new();
        loop {
            last = (self.lines.recv_timeout(Duration::from_secs(20)))
                .unwrap_or_else(|_| panic!("Expected {state}, last was {last}"));
            let mut words = last.split(' ');
            let same = words.next() == Some(state);
            let applied = words.next().unwrap().parse().unwrap();
            if same && words.next() == Some(&pending.to_string()) && ready(applied) {
                return applied;
            }
        }
    }

    fn edit(&mut self) {
        writeln!(self.stdin.as_mut().unwrap(), "edit").unwrap();
    }

    fn stop(mut self) {
        drop(self.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

/// An even number of edits that leaves no tab behind. In steps, because
/// each wait has a fixed limit and a busy machine confirms edits slowly.
async fn ordinary(peer: &Peer, count: u64) -> u64 {
    let mut left = count / 2;
    while left > 0 {
        let step = left.min(40);
        left -= step;
        peer.client
            .edit_batch(|_, add| {
                for _ in 0..step {
                    let command = page();
                    let Command::Open { id, .. } = command else {
                        unreachable!()
                    };
                    add(command);
                    add(Command::close(id));
                }
                Ok(())
            })
            .unwrap();
        until(&peer.client, |s| s.pending == 0).await;
    }
    peer.client.snapshot().applied
}

fn settings(peer: &Peer) {
    peer.client
        .edit_batch(|model, add| {
            for edit in [
                FilterEdit::Enabled {
                    prior: model.filters.enabled.revision,
                    on: false,
                },
                FilterEdit::Site {
                    site: "example.nl".into(),
                    prior: None,
                    on: Some(false),
                },
                FilterEdit::Rules {
                    remove: vec![],
                    add: vec![RuleLine {
                        id: Id::new_v4(),
                        text: "||ads.test^".into(),
                    }],
                    after: None,
                },
            ] {
                add(Command::Filter(edit));
            }
            Ok(())
        })
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires an earlier build. Run crates/session/tests/previous/test.sh."]
async fn an_earlier_build_pauses_at_the_log_and_never_shares_a_copy_without_settings() {
    // It joins after the settings exist, or returns to find them.
    for returning in [false, true] {
        let (dir, owner) = setup().await;
        let stream = owner.profile.binding.stream;
        let zero = Revision::default();
        let (mut invite, mut joining) = owner.invite().await;
        joining.advance().await.unwrap();
        invite.advance(&owner.profile).await.unwrap();
        let device = joining.finish().unwrap().binding.device;
        let file = dir.path().join("joining.json");
        std::fs::write(&file, serde_json::to_vec(&joining).unwrap()).unwrap();
        let db = dir.path().join(device.to_string());
        if returning {
            let earlier = Earlier::start(&db, &file);
            earlier.wait("Connected", 0, |n| n == 0);
            // Enough to share a checkpoint of its own before the settings.
            let seen = ordinary(&owner, 600).await;
            earlier.wait("Connected", 0, |n| n == seen);
            earlier.stop();
        } else {
            ordinary(&owner, 600).await;
        }
        let last = owner.client.snapshot().applied;
        settings(&owner);
        let head = ordinary(&owner, INTERVAL + 20).await;
        let (point, _) = stored(&dir, stream, head, zero).await;
        assert_eq!(point.author, owner.id());

        let mut earlier = Earlier::start(&db, &file);
        // It receives in groups, and drops the group with the unknown edit.
        let reached = earlier.wait(PAUSED, 0, |n| n <= last);
        // Its own work stays in the outbox.
        earlier.edit();
        earlier.wait(PAUSED, 1, |n| n == reached);
        // Others continue for long enough to replace every checkpoint.
        let head = ordinary(&owner, INTERVAL + 20).await;
        let (point, _) = stored(&dir, stream, head, zero).await;
        assert_eq!(point.author, owner.id());
        earlier.stop();
        let earlier = Earlier::start(&db, &file);
        let reached = earlier.wait(PAUSED, 1, |n| n <= last);
        assert!(reached > 500, "{reached}");
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(stored(&dir, stream, head, zero).await.0, point);
        earlier.stop();

        // The same database in this build.
        let profile = joining.finish().unwrap();
        let client = Client::start_borrowed(&db, &profile, false).unwrap();
        client
            .enable_personal(&profile, Some(joining.history().unwrap()))
            .unwrap();
        client.set_online(true);
        let updated = Peer { client, profile };
        for peer in [&owner, &updated] {
            until(&peer.client, |s| s.applied == head + 1 && s.pending == 0).await;
        }
        let model = owner.client.snapshot().model.clone().unwrap();
        assert_eq!(updated.client.snapshot().model.as_ref(), Some(&model));
        assert_eq!(updated.client.snapshot().conflicts, 0);
        assert!(!model.filters.enabled.value && model.filters.rules.len() == 1);
        assert!(
            model
                .spaces
                .values()
                .any(|s| s.name.value == "From the older build")
        );
        // Both can still change what the other one set.
        updated
            .client
            .edit(Command::Filter(FilterEdit::Enabled {
                prior: model.filters.enabled.revision,
                on: true,
            }))
            .unwrap();
        for peer in [&owner, &updated] {
            until(&peer.client, |s| {
                s.applied == head + 2 && s.model.as_ref().unwrap().filters.enabled.value
            })
            .await;
        }
        assert_eq!(updated.client.snapshot().conflicts, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires an earlier build. Run crates/session/tests/previous/test.sh."]
async fn an_earlier_build_pauses_on_password_policy_until_upgraded() {
    use mellow_model::{PasswordAccess, PasswordEdit};
    let (dir, owner) = setup().await;
    let (mut invite, mut joining) = owner.invite().await;
    joining.advance().await.unwrap();
    invite.advance(&owner.profile).await.unwrap();
    let profile = joining.finish().unwrap();
    let file = dir.path().join("joining.json");
    std::fs::write(&file, serde_json::to_vec(&joining).unwrap()).unwrap();
    let db = dir.path().join(profile.binding.device.to_string());
    let mut earlier = Earlier::start(&db, &file);
    earlier.wait("Connected", 0, |n| n == 0);
    owner
        .client
        .edit(Command::Password(PasswordEdit::Access {
            space: HOME,
            prior: HOME,
            access: PasswordAccess::Off,
        }))
        .unwrap();
    earlier.wait(PAUSED, 0, |n| n == 0);
    earlier.edit();
    earlier.wait(PAUSED, 1, |n| n == 0);
    earlier.stop();
    let upgraded = Peer::start(&dir, &joining).await;
    for peer in [&owner, &upgraded] {
        until(&peer.client, |s| s.applied == 2 && s.pending == 0).await;
        let model = peer.client.snapshot().model.clone().unwrap();
        assert_eq!(
            model.spaces[&HOME].passwords.access.value,
            Some(PasswordAccess::Off)
        );
        assert_eq!(model.spaces.len(), 2);
    }
}
