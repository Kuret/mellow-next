//! Transactional device enrollment. A permit can reserve one slot but
//! cannot read a log or collect the encrypted answer for that slot.
pub(super) mod candidate;

use super::{Log, setup::personal};
use anyhow::Result;
use mellow_wire::{
    Id, Stream,
    link::{Action, Candidate, Credential, MAX_GRANT, Reply, Request, Ticket, VERSION},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

struct Invitation {
    issuer: Option<Id>,
    applicant: Option<Candidate>,
    grant: Option<String>,
}

fn lookup(db: &Connection, ticket: Ticket) -> Result<Option<Invitation>> {
    let mut statement = db.prepare(
        "SELECT issuer,candidate,credential,request,grant FROM invitations
         WHERE permit=? AND scope=? AND epoch=?",
    )?;
    let mut rows = statement.query(params![
        ticket.permit,
        ticket.stream.scope.to_string(),
        ticket.stream.epoch.to_string()
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let issuer = row
        .get::<_, Option<String>>(0)?
        .map(|s| s.parse())
        .transpose()?;
    let applicant = if let Some(id) = row.get::<_, Option<String>>(1)? {
        Some(Candidate {
            device: id.parse()?,
            credential: row.get(2)?,
            proof: row.get(3)?,
        })
    } else {
        None
    };
    Ok(Some(Invitation {
        issuer,
        applicant,
        grant: row.get(4)?,
    }))
}

fn member(db: &Connection, stream: Stream, auth: &Credential) -> Result<Option<Id>> {
    let id: Option<String> = db
        .query_row(
            "SELECT a.device FROM admissions a JOIN devices d USING(device)
         JOIN members m ON m.device=a.device AND m.scope=a.scope
         WHERE a.scope=? AND a.epoch=? AND d.credential=? AND d.revoked=0",
            params![stream.scope.to_string(), stream.epoch.to_string(), auth],
            |r| r.get(0),
        )
        .optional()?;
    Ok(id.map(|s| s.parse()).transpose()?)
}

fn already_linked(
    db: &Connection,
    ticket: Ticket,
    auth: &Credential,
    action: &Action,
) -> Result<Option<Reply>> {
    let (device, issued_by): (String, Option<String>) = match db
        .query_row(
            "SELECT device,issuer FROM admissions JOIN devices USING(device)
             JOIN members USING(device,scope)
             WHERE permit=? AND scope=? AND epoch=? AND revoked=0",
            params![
                ticket.permit,
                ticket.stream.scope.to_string(),
                ticket.stream.epoch.to_string()
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    {
        Some(pair) => pair,
        None => return Ok(None),
    };
    let id = device.parse()?;
    let Some(actor) = member(db, ticket.stream, auth)? else {
        return Ok(Some(Reply::Denied));
    };
    let allowed = match action {
        Action::Activate(target) | Action::Collect(target) | Action::Withdraw(target) => {
            *target == id && actor == id
        }
        Action::Inspect | Action::Invite | Action::Approve { .. } | Action::Cancel => {
            issued_by == Some(actor.to_string())
        }
        Action::Apply(_) => false,
    };
    Ok(Some(if allowed {
        Reply::Active(id)
    } else {
        Reply::Denied
    }))
}

fn valid_sealed(text: &str, max: usize) -> bool {
    (54..=max).contains(&text.len())
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn cancel(db: &Connection, ticket: Ticket) -> Result<Reply> {
    db.execute("DELETE FROM invitations WHERE permit=?", [ticket.permit])?;
    Ok(Reply::Cancelled)
}

fn controller(
    db: &Connection,
    ticket: Ticket,
    owner: Id,
    action: Action,
    offer: Option<Invitation>,
) -> Result<Reply> {
    let Some(offer) = offer else {
        if !matches!(action, Action::Invite) {
            return Ok(Reply::Denied);
        }
        if !candidate::available(db, &ticket.permit)? {
            return Ok(Reply::Denied);
        }
        // Reserve a recipient slot now, before the new device can store a
        // credential whose activation would exceed the bounded roster.
        let reserved = db.query_row(
            "SELECT (SELECT count(*) FROM admissions WHERE retired=0)+(SELECT count(*) FROM invitations)",[],|r|r.get::<_,usize>(0))?;
        if reserved >= mellow_wire::devices::LIMIT {
            return Ok(Reply::Busy);
        }
        let inserted = db.execute(
            "INSERT INTO invitations(permit,scope,epoch,issuer,created,expires)
             VALUES(?,?,?,?,unixepoch(),unixepoch()+600) ON CONFLICT DO NOTHING",
            params![
                ticket.permit,
                ticket.stream.scope.to_string(),
                ticket.stream.epoch.to_string(),
                owner.to_string()
            ],
        )?;
        return Ok(if inserted == 1 {
            Reply::Pending
        } else {
            Reply::Busy
        });
    };
    if offer.issuer != Some(owner) {
        return Ok(Reply::Denied);
    }
    Ok(match action {
        Action::Invite | Action::Inspect => {
            if offer.grant.is_some() {
                Reply::Approved
            } else {
                offer.applicant.map_or(Reply::Pending, Reply::Review)
            }
        }
        Action::Approve {
            candidate,
            grant,
            revision,
        } if Some(&candidate) == offer.applicant.as_ref()
            && valid_sealed(&grant, MAX_GRANT)
            && revision == super::devices::latest(db)? =>
        {
            // A retry never changes an answer that may already be on the phone.
            db.execute(
                "UPDATE invitations SET grant=? WHERE permit=? AND grant IS NULL",
                params![grant, ticket.permit],
            )?;
            Reply::Approved
        }
        Action::Cancel => return cancel(db, ticket),
        _ => Reply::Denied,
    })
}

fn exchange(db: &Connection, auth: &Credential, ticket: Ticket, action: Action) -> Result<Reply> {
    if let Some(reply) = already_linked(db, ticket, auth, &action)? {
        return Ok(reply);
    }
    let slot = lookup(db, ticket)?;
    match action {
        Action::Invite | Action::Inspect | Action::Approve { .. } | Action::Cancel => {
            let Some(actor) = member(db, ticket.stream, auth)? else {
                return Ok(Reply::Denied);
            };
            controller(db, ticket, actor, action, slot)
        }
        Action::Apply(person) if auth == &ticket.permit => {
            let Some(offer) = slot else {
                return Ok(Reply::Denied);
            };
            candidate::apply(db, ticket, offer, person)
        }
        Action::Collect(id) | Action::Activate(id) | Action::Withdraw(id) => {
            let Some(offer) = slot else {
                return Ok(Reply::Denied);
            };
            if !offer
                .applicant
                .as_ref()
                .is_some_and(|p| p.device == id && p.credential == *auth)
            {
                return Ok(Reply::Denied);
            }
            candidate::complete(db, ticket, offer, action)
        }
        _ => Ok(Reply::Denied),
    }
}

impl Log {
    /// Reject unrelated upgrades cheaply. Recheck the actor and its exact
    /// role under the write lock when its one request arrives.
    pub fn recognizes_link(&self, auth: &Credential) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM admissions JOIN devices USING(device)
                           JOIN members USING(device,scope)
                           WHERE credential=?1 AND revoked=0)
                 OR EXISTS(SELECT 1 FROM invitations WHERE (permit=?1 OR credential=?1)
                           AND created<=unixepoch() AND expires>unixepoch())",
            [auth],
            |r| r.get(0),
        )?)
    }

    pub fn register(&mut self, auth: Credential, request: Request) -> Result<Reply> {
        let ticket = request.ticket;
        if request.version != VERSION || ticket.permit == [0; 32] {
            return Ok(Reply::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if personal(&tx, self.server)? != Some(ticket.stream) {
            return Ok(Reply::Denied);
        }
        tx.execute(
            "DELETE FROM invitations WHERE created>unixepoch() OR expires<=unixepoch()
             OR (issuer IS NOT NULL AND NOT EXISTS(
                SELECT 1 FROM devices d JOIN admissions a USING(device) JOIN members m USING(device,scope)
                WHERE d.revoked=0 AND d.device=invitations.issuer AND
                    a.scope=invitations.scope AND a.epoch=invitations.epoch))", [])?;
        let reply = exchange(&tx, &auth, ticket, request.action)?;
        tx.commit()?;
        Ok(reply)
    }
}
