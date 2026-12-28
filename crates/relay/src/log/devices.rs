//! A key change and the removal it covers share one transaction. This is
//! also the writer lock used for appends, new admissions and CLI revocations.
use super::{
    Connection, Id, Log, OptionalExtension, Result, Stop, Stream, TransactionBehavior, params,
    setup,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use mellow_wire::devices::*;
use mellow_wire::link::Credential;

pub(super) fn latest(db: &Connection) -> Result<Revision> {
    let row: Option<(u32, String)> = db
        .query_row(
            "SELECT number,stamp FROM delivery WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match row {
        None => Ok(Revision::default()),
        Some((number, id)) => {
            let revision = Revision {
                number,
                id: id.parse()?,
            };
            anyhow::ensure!(revision.valid(), "Invalid key revision.");
            Ok(revision)
        }
    }
}

pub(super) fn current(db: &Connection) -> Result<Option<Package>> {
    let revision = latest(db)?;
    if revision.number == 0 {
        return Ok(None);
    }
    Ok(Some(Package {
        revision,
        sealed: db.query_row("SELECT sealed FROM delivery WHERE singleton=1", [], |row| {
            row.get(0)
        })?,
    }))
}

fn members(db: &Connection) -> Result<Roster> {
    let revision = latest(db)?;
    let mut query = db.prepare(
        "SELECT a.device, a.issuer, d.revoked, a.card FROM admissions a
        JOIN devices d USING(device) WHERE retired=0 ORDER BY a.device LIMIT ?",
    )?;
    let mut rows = query.query([LIMIT + 1])?;
    let mut members = vec![];
    while let Some(row) = rows.next()? {
        members.push(Member {
            device: row.get::<_, String>(0)?.parse()?,
            issuer: row
                .get::<_, Option<String>>(1)?
                .map(|s| s.parse())
                .transpose()?,
            revoked: row.get(2)?,
            card: row.get(3)?,
        });
    }
    anyhow::ensure!(members.len() <= LIMIT, "Too many linked devices.");
    Ok(Roster { revision, members })
}

pub(super) fn bounded(value: &str, limit: usize) -> bool {
    (56..=limit).contains(&value.len()) && B64.decode(value).is_ok()
}

fn remove(tx: &Connection, actor: Id, request: Removal) -> Result<Reply> {
    let Removal {
        target,
        expected,
        mut remaining,
        package,
    } = request;
    if actor == target
        || remaining.len() >= LIMIT
        || !package.revision.succeeds(expected)
        || !bounded(&package.sealed, MAX_PACKAGE)
    {
        return Ok(Reply::Denied);
    }
    let prior = members(tx)?;
    if prior.revision != expected || !prior.members.iter().any(|m| m.device == target) {
        return Ok(Reply::Changed);
    }
    // A revocation from the CLI disables access immediately. The next
    // rotation must also exclude EVERY such credential from the handoff.
    let mut survivors = Vec::new();
    for member in prior.members {
        if member.device != target && !member.revoked {
            if member.card.is_none() {
                return Ok(Reply::Changed);
            }
            survivors.push(member.device);
        }
    }
    remaining.sort_unstable();
    survivors.sort_unstable();
    if survivors != remaining || !survivors.contains(&actor) {
        return Ok(Reply::Changed);
    }
    tx.execute(
        "UPDATE devices SET revoked=1 WHERE device=?",
        [target.to_string()],
    )?;
    tx.execute("UPDATE admissions SET retired=1, card=NULL WHERE device IN (SELECT device FROM devices WHERE revoked=1)",[])?;
    // An approval in progress only carries the previous key history.
    tx.execute("DELETE FROM invitations", [])?;
    tx.execute("DELETE FROM join_checkpoint", [])?;
    let revision = package.revision;
    tx.execute(
        "INSERT INTO delivery(singleton,number,stamp,author,target,sealed) VALUES(1,?,?,?,?,?)
        ON CONFLICT(singleton) DO UPDATE SET number=excluded.number,stamp=excluded.stamp,
          author=excluded.author,target=excluded.target,sealed=excluded.sealed",
        params![
            revision.number,
            revision.id.to_string(),
            actor.to_string(),
            target.to_string(),
            package.sealed
        ],
    )?;
    Ok(Reply::Removed(revision))
}

impl Log {
    pub(crate) fn delivery_revision(&self) -> Result<Revision> {
        latest(&self.db)
    }

    pub fn register_card(
        &mut self,
        device: Id,
        account: Stream,
        revision: Revision,
        card: &str,
    ) -> Result<Result<(), Stop>> {
        if !revision.valid() || !bounded(card, MAX_CARD) {
            return Ok(Err(Stop::Invalid));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if setup::personal(&tx, self.server)? != Some(account) {
            return Ok(Err(Stop::WrongStream));
        }
        if !Self::member(&tx, device, account.scope)? {
            return Ok(Err(Stop::Access));
        }
        let head = latest(&tx)?;
        if head.number < revision.number
            || (head.number == revision.number && head.id != revision.id)
        {
            return Ok(Err(Stop::Rollback));
        }
        let source = device.to_string();
        let prior: Option<Option<String>> = tx
            .query_row(
                "SELECT card FROM admissions WHERE device=? AND retired=0",
                [&source],
                |row| row.get(0),
            )
            .optional()?;
        match prior {
            None => return Ok(Err(Stop::Access)),
            Some(None) => {
                if tx.execute(
                    "UPDATE OR IGNORE admissions SET card=? WHERE device=? AND card IS NULL",
                    params![card, source],
                )? != 1
                {
                    return Ok(Err(Stop::Invalid));
                }
            }
            Some(Some(value)) if value != card => return Ok(Err(Stop::Access)),
            _ => {}
        }
        tx.commit()?;
        Ok(if head == revision {
            Ok(())
        } else {
            Err(Stop::Rekey)
        })
    }

    pub fn manage(&mut self, auth: Credential, request: Request) -> Result<Reply> {
        if request.version != VERSION {
            return Ok(Reply::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if setup::personal(&tx, self.server)? != Some(request.account) {
            return Ok(Reply::Denied);
        }
        let source: Option<String> = tx
            .query_row(
                "SELECT a.device FROM admissions a JOIN devices d USING(device)
            WHERE d.credential=? AND d.revoked=0 AND a.retired=0 AND a.scope=? AND a.epoch=?",
                params![
                    auth,
                    request.account.scope.to_string(),
                    request.account.epoch.to_string()
                ],
                |r| r.get(0),
            )
            .optional()?;
        let Some(actor) = source else {
            return Ok(Reply::Denied);
        };
        let actor = actor.parse()?;
        if !Self::member(&tx, actor, request.account.scope)? {
            return Ok(Reply::Denied);
        }
        let reply = match request.action {
            Action::List => Reply::Devices(members(&tx)?),
            Action::CheckServer {
                previous,
                positions,
            } => {
                if matches!(
                    setup::transport(&tx)?,
                    mellow_wire::link::Transport::Direct(_)
                ) && tx
                    .prepare("SELECT 1 FROM retired_relay_keys WHERE pin=?")?
                    .exists([previous])?
                    && Self::match_positions(&tx, request.account, None, &positions)?.is_ok()
                {
                    Reply::Devices(members(&tx)?)
                } else {
                    Reply::Changed
                }
            }
            Action::Fetch => Reply::Current(current(&tx)?),
            Action::Remove(change) => remove(&tx, actor, change)?,
            Action::Reserve(create) => {
                super::recovery::reserve(&tx, actor, request.account, create)?
            }
        };
        tx.commit()?;
        Ok(reply)
    }
}
