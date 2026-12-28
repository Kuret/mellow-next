#![cfg(target_os = "linux")]
//! The database is the commit point for a direct server key change.
//! Only public fingerprints enter this journal. Device authentication,
//! stream epochs and existing operation receipts stay intact.
use super::{Connection, Log, Stream, TransactionBehavior, setup};
use anyhow::{Context, Result, ensure};
use mellow_wire::link::{Credential, ServerChange, Transport};

fn last(db: &Connection, label: Option<&str>) -> Result<Credential> {
    let mut statement =
        db.prepare("SELECT pin FROM retired_relay_keys ORDER BY generation DESC")?;
    let mut rows = statement.query([])?;
    let mut choice = None;
    while let Some(row) = rows.next()? {
        let pin: Credential = row.get(0)?;
        if let Some(label) = label {
            if !Transport::server_id(pin).eq_ignore_ascii_case(label) {
                continue;
            }
            ensure!(
                choice.is_none(),
                "More than one key matches this server ID."
            );
        }
        choice = Some(pin);
        if label.is_none() {
            break;
        }
    }
    choice.context("No previous server key found.")
}

impl Log {
    pub(crate) fn account(&self) -> Result<Stream> {
        setup::personal(&self.db, self.server)?.context("Choose a personal sync relay.")
    }

    /// A consumed bootstrap file belongs to this installation even when
    /// its address no longer matches the relay after a key change.
    pub fn first_device_joined(&self, ticket: mellow_wire::link::Ticket) -> Result<bool> {
        Ok(self.account()? == ticket.stream
            && self
                .db
                .prepare("SELECT 1 FROM admissions WHERE issuer IS NULL AND permit=?")?
                .exists([ticket.permit])?)
    }

    pub(crate) fn can_renew(&self) -> Result<()> {
        ensure!(
            matches!(self.transport()?, Transport::Direct(_))
                && self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM admissions JOIN devices USING(device)
                         JOIN members USING(device,scope) JOIN personal_sync USING(scope,epoch)
                         WHERE revoked=0)",
                    [],
                    |row| row.get::<_, bool>(0),
                )?,
            "Link a device to the direct relay before changing its server key."
        );
        Ok(())
    }

    pub(crate) fn replace_pin(
        &mut self,
        stream: Stream,
        previous: Credential,
        next: Credential,
    ) -> Result<()> {
        ensure!(
            stream.server == self.server && previous != next && next != [0; 32],
            "This server key change is invalid."
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            setup::personal(&tx, self.server)? == Some(stream),
            "The sync account changed."
        );
        let current = setup::transport(&tx)?;
        if current == Transport::Direct(next) {
            // Recover from a crash after COMMIT but before file cleanup.
            ensure!(
                last(&tx, None)? == previous,
                "The previous server key does not match."
            );
            return Ok(());
        }
        ensure!(
            current == Transport::Direct(previous)
                && !tx
                    .prepare("SELECT 1 FROM retired_relay_keys WHERE pin=?")?
                    .exists([next])?,
            "The server key changed or the new key has already been retired."
        );
        tx.execute("INSERT INTO retired_relay_keys(pin) VALUES (?)", [previous])?;
        ensure!(
            tx.execute(
                "UPDATE server SET direct_pin=?1 WHERE singleton=1 AND direct_pin=?2",
                [&next, &previous]
            )? == 1,
            "The current server key does not match."
        );
        // Unclaimed invitations point to the old TLS key and cannot
        // admit a device after the cutover. Active memberships survive.
        tx.execute("DELETE FROM invitations", [])?;
        tx.commit()?;
        Ok(())
    }

    pub fn server_change(&self, endpoint: &str, previous_id: Option<&str>) -> Result<ServerChange> {
        ensure!(
            Transport::parse(endpoint) == Some(self.transport()?),
            "Check that the server key matches the relay address."
        );
        let pin = last(&self.db, previous_id)?;
        ServerChange::new(self.account()?, pin, endpoint).context("Invalid server key change.")
    }
}
#[cfg(test)]
impl Log {
    pub(crate) fn add_test_device(
        &mut self,
        ticket: mellow_wire::link::Ticket,
    ) -> Result<mellow_wire::Id> {
        use mellow_wire::link::{Action, Candidate, Reply, Request, VERSION};
        let device = mellow_wire::Id::new_v4();
        let credential = [22; 32];
        let request = |action| Request {
            ticket,
            action,
            version: VERSION,
        };
        let open = Action::Apply(Candidate {
            device,
            credential,
            proof: String::new(),
        });
        ensure!(self.register(ticket.permit, request(open))? == Reply::Approved);
        ensure!(
            self.register(credential, request(Action::Activate(device)))? == Reply::Active(device)
        );
        Ok(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::link::{Action, Reply, Request, Ticket, VERSION};

    fn endpoint(pin: u8) -> String {
        Transport::direct_endpoint("localhost:8443", [pin; 32]).unwrap()
    }

    #[test]
    fn retired_server_keys_cannot_return_and_offline_devices_can_skip_generations() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("relay.sqlite");
        let mut db = Log::create(&path)?;
        let first = db.first_device(&endpoint(1), false)?.ticket();
        assert!(db.can_renew().is_err());
        let device = db.add_test_device(first)?;
        db.can_renew()?;
        let stream = first.stream;
        let pending = Ticket {
            permit: [55; 32],
            ..first
        };
        assert!(
            db.register(
                [22; 32],
                Request {
                    version: VERSION,
                    ticket: pending,
                    action: Action::Invite
                }
            )? == Reply::Pending
        );
        assert!(db.recognizes_link(&pending.permit)?);
        assert!(db.server_change(&endpoint(1), None).is_err());
        for i in 1..=4 {
            let from = [i; 32];
            let to = [i + 1; 32];
            db.replace_pin(stream, from, to)?;
            db.replace_pin(stream, from, to)?;
            assert!(!db.recognizes_link(&pending.permit)?);
            assert!(db.replace_pin(stream, to, from).is_err());
            assert!(db.replace_pin(stream, from, [67; 32]).is_err());
            assert!(db.server_change(&endpoint(i), None).is_err());
            let next = endpoint(i + 1);
            let default = db.server_change(&next, None)?;
            assert_eq!(
                default.destination(stream, &endpoint(i)),
                Some(next.as_str())
            );
            for old in 1..=i {
                let id = Transport::server_id([old; 32]);
                let code = db.server_change(&next, Some(&id.to_lowercase()))?;
                assert_eq!(
                    code.destination(stream, &endpoint(old)),
                    Some(next.as_str())
                );
            }
            assert!(db.server_change(&next, Some("not a server ID")).is_err());
            assert_eq!(db.authenticate(&[22; 32])?, Some(device));
            assert_eq!(db.follow(device, stream, 0)?, Ok(0));
        }
        let backup = home.path().join("copy");
        db.backup(&backup)?;
        assert_eq!(Log::verify_backup(&backup)?.server, stream.server);
        Connection::open(&backup)?.execute(
            "UPDATE server SET direct_pin=(SELECT pin FROM retired_relay_keys LIMIT 1)",
            [],
        )?;
        assert!(Log::verify_backup(&backup).is_err());
        assert!(Log::open(&backup)?.transport().is_err());
        Connection::open(&backup)?.execute("UPDATE server SET direct_pin=NULL", [])?;
        assert!(Log::open(&backup)?.transport().is_err());
        assert!(db.replace_pin(stream, [5; 32], [2; 32]).is_err());
        db.revoke(device)?;
        assert!(db.can_renew().is_err());
        Ok(())
    }

    #[test]
    fn the_new_server_must_recognize_the_device_and_every_saved_position() -> Result<()> {
        use mellow_wire::{Envelope, Header, Id, Position, devices as d};
        let home = tempfile::tempdir()?;
        let mut db = Log::create(&home.path().join("relay.sqlite"))?;
        let ticket = db.first_device(&endpoint(1), false)?.ticket();
        let root = ticket.stream;
        let author = db.add_test_device(ticket)?;
        let space = Stream {
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
            ..root
        };
        assert_eq!(db.follow_space(author, root, space, 0, true)?, Ok(0));
        let mut append = |stream: Stream| -> Result<Position> {
            let op = Id::new_v4();
            let header = Header {
                version: mellow_wire::VERSION,
                stream,
                author,
                counter: 1,
                op,
            };
            assert!(
                db.append(
                    author,
                    stream,
                    Envelope {
                        header,
                        sealed: "b".repeat(56)
                    }
                )?
                .is_ok()
            );
            Ok(Position {
                scope: stream.scope,
                epoch: stream.epoch,
                seq: 1,
                op,
            })
        };
        let a = append(root)?;
        let b = append(space)?;
        let check = |previous, positions| d::Request {
            version: d::VERSION,
            account: root,
            action: d::Action::CheckServer {
                previous,
                positions,
            },
        };
        let request = || check([1; 32], vec![a, b]);
        assert!(matches!(db.manage([22; 32], request())?, d::Reply::Changed));
        db.replace_pin(root, [1; 32], [2; 32])?;
        assert!(matches!(
            db.manage([22; 32], request())?,
            d::Reply::Devices(_)
        ));
        assert!(matches!(
            db.manage([22; 32], check([3; 32], vec![]))?,
            d::Reply::Changed
        ));
        for sample in [
            vec![a, b, a],
            vec![a, Position { seq: 2, ..b }],
            vec![
                Position {
                    op: Id::new_v4(),
                    ..a
                },
                b,
            ],
            vec![
                a,
                Position {
                    epoch: Id::new_v4(),
                    ..b
                },
            ],
        ] {
            assert!(matches!(
                db.manage([22; 32], check([1; 32], sample))?,
                d::Reply::Changed
            ));
        }
        db.revoke(author)?;
        assert!(matches!(db.manage([22; 32], request())?, d::Reply::Denied));
        Ok(())
    }

    #[test]
    fn an_interrupted_replacement_never_authorizes_a_retired_key() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut db = Log::create(&home.path().join("db"))?;
        let first = db.first_device(&endpoint(3), false)?.ticket();
        db.add_test_device(first)?;
        let stream = first.stream;
        let other = Stream {
            epoch: mellow_wire::Id::new_v4(),
            ..stream
        };
        assert!(db.replace_pin(other, [3; 32], [4; 32]).is_err());
        db.db.execute_batch(
            "CREATE TRIGGER stop_update BEFORE UPDATE OF direct_pin ON server
                             BEGIN SELECT raise(ABORT, 'simulated failure'); END;",
        )?;
        assert!(db.replace_pin(stream, [3; 32], [4; 32]).is_err());
        assert_eq!(db.transport()?, Transport::Direct([3; 32]));
        assert!(last(&db.db, None).is_err());
        db.db.execute_batch("DROP TRIGGER stop_update")?;
        db.replace_pin(stream, [3; 32], [4; 32])?;
        assert!(db.replace_pin(stream, [99; 32], [4; 32]).is_err());
        Ok(())
    }
}
