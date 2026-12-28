//! Initialize one empty account. No device or vault exists until the
//! receiving browser generates its keys and confirms activation.
use super::{Connection, Id, Log, OptionalExtension, Stream, TransactionBehavior, params};
use anyhow::{Context, Result, ensure};
use mellow_wire::link::{LinkCode, Transport};

pub(super) fn personal(db: &Connection, server: Id) -> Result<Option<Stream>> {
    let ids = db
        .query_row(
            "SELECT scope,epoch FROM personal_sync JOIN streams USING(scope,epoch)
         WHERE singleton=1 AND NOT EXISTS(SELECT 1 FROM scopes WHERE child=scope)",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    ids.map(|(scope, epoch)| {
        Ok(Stream {
            server,
            scope: scope.parse()?,
            epoch: epoch.parse()?,
        })
    })
    .transpose()
}

pub(super) fn transport(db: &Connection) -> Result<Transport> {
    let pin: Option<[u8; 32]> = db
        .query_row(
            "SELECT direct_pin FROM server WHERE singleton=1
           AND NOT EXISTS(SELECT 1 FROM retired_relay_keys
                          WHERE direct_pin IS NULL OR pin=direct_pin)",
            [],
            |row| row.get(0),
        )
        .context("The relay identity is missing or has already been retired.")?;
    ensure!(pin != Some([0; 32]), "The relay identity is missing.");
    Ok(pin.map_or(Transport::Proxy, Transport::Direct))
}

impl Log {
    pub fn transport(&self) -> Result<Transport> {
        transport(&self.db)
    }

    pub fn is_personal(&self) -> bool {
        matches!(personal(&self.db, self.server), Ok(Some(_)))
    }

    pub fn first_device(&mut self, endpoint: &str, reissue: bool) -> Result<LinkCode> {
        let mode = Transport::parse(endpoint).context("Invalid relay address.")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stream = if reissue {
            ensure!(
                transport(&tx)? == mode,
                "Use the original relay identity to reissue a setup code."
            );
            let stream = personal(&tx, self.server)?.context("No personal relay to set up.")?;
            ensure!(tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM admissions) AND NOT EXISTS(SELECT 1 FROM devices)
                 AND NOT EXISTS(SELECT 1 FROM streams WHERE head!=0) AND NOT EXISTS(SELECT 1 FROM log)",
                [], |r|r.get::<_,bool>(0))?,
                "This relay has already been used. Link devices in the browser."
            );
            tx.execute("DELETE FROM invitations WHERE issuer IS NULL", [])?;
            stream
        } else {
            ensure!(tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM streams) AND NOT EXISTS(SELECT 1 FROM devices)",
                [], |r|r.get::<_,bool>(0))?, "Set up a new relay in an empty database.");
            if let Transport::Direct(pin) = mode {
                ensure!(
                    tx.execute(
                        "UPDATE server SET direct_pin=? WHERE singleton=1 AND direct_pin IS NULL",
                        [pin]
                    )? == 1,
                    "The relay already has an identity."
                );
            }
            let stream = Stream {
                server: self.server,
                scope: Id::new_v4(),
                epoch: Id::new_v4(),
            };
            let args = params![stream.scope.to_string(), stream.epoch.to_string()];
            tx.execute("INSERT INTO streams(scope,epoch) VALUES(?,?)", args)?;
            tx.execute("INSERT INTO personal_sync VALUES(1,?,?)", args)?;
            stream
        };
        let permit = mode.issue();
        let code = LinkCode::new(endpoint, stream, &permit, None)
            .context("Check the relay address. Use wss://host/v1/live.")?;
        tx.execute(
            "INSERT INTO invitations(permit,scope,epoch,created,expires) VALUES(?,?,?,unixepoch(),unixepoch()+3600)",
            params![code.ticket().permit,stream.scope.to_string(),stream.epoch.to_string()])?;
        tx.commit()?;
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SITE: &str = "wss://sync.example/v1/live";

    #[test]
    fn setup_binds_the_original_relay_key() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("relay.sqlite");
        let endpoint = Transport::direct_endpoint("localhost:8443", [5; 32]).unwrap();
        let other = Transport::direct_endpoint("localhost:8443", [6; 32]).unwrap();
        let mut db = Log::create(&path)?;
        let first = db.first_device(&endpoint, false)?;
        assert_eq!(db.transport()?, Transport::Direct([5; 32]));
        assert!(db.first_device(SITE, true).is_err());
        assert!(db.first_device(&other, true).is_err());
        assert!(db.recognizes_link(&first.ticket().permit)?);
        drop(db);
        let mut db = Log::open(&path)?;
        assert_eq!(db.transport()?, Transport::Direct([5; 32]));
        db.first_device(&endpoint, true)?;
        assert!(!db.recognizes_link(&first.ticket().permit)?);
        let backup = dir.path().join("backup");
        db.backup(&backup)?;
        Log::verify_backup(&backup)?;
        Ok(())
    }

    #[test]
    fn only_a_new_relay_can_issue_a_first_device_code() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("relay.sqlite");
        let mut db = Log::create(&path)?;
        assert!(db.first_device("ws://sync.example/v1/live", false).is_err());
        assert!(db.first_device(SITE, true).is_err());
        let first = db.first_device(SITE, false)?;
        assert!(first.transfer_key().is_none());
        assert!(db.first_device(SITE, false).is_err());
        assert!(db.enroll(first.stream).is_err());
        let mut db = Log::open(&path)?;
        let next = db.first_device(SITE, true)?;
        assert_eq!(next.stream, first.stream);
        assert!(first.permit() != next.permit());
        assert!(db.authenticate(&next.ticket().permit)?.is_none());
        assert_eq!(
            db.db.query_row(
                "SELECT count(*) FROM invitations WHERE permit=? AND expires-created=3600",
                [next.ticket().permit],
                |r| r.get::<_, u32>(0)
            )?,
            1
        );
        assert_eq!(
            db.db
                .query_row("SELECT count(*) FROM invitations", [], |r| r
                    .get::<_, u32>(0))?,
            1
        );
        let mut lab = Log::create(&temp.path().join("lab"))?;
        lab.add_stream()?;
        assert!(lab.first_device(SITE, true).is_err());
        assert!(lab.first_device(SITE, false).is_err());
        Ok(())
    }
}
