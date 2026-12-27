//! A dormant slot receives key changes but has no log membership. On
//! redemption replace it with a new UUID and a new credential in one write.
use super::{
    Connection, Id, Log, OptionalExtension, Result, Stream, TransactionBehavior,
    devices as delivery, invitation::candidate, params, setup,
};
use mellow_wire::{
    devices::{self, Reply as Reserved},
    link::Credential,
    recovery::*,
};

pub(super) fn reserve(
    tx: &Connection,
    owner: Id,
    account: Stream,
    create: Create,
) -> Result<Reserved> {
    let Create {
        revision,
        slot,
        permit,
        proof,
        card,
        body,
    } = create;
    if slot.is_nil()
        || permit == proof
        || !delivery::bounded(&card, devices::MAX_CARD)
        || !delivery::bounded(&body, MAX_RECORD)
    {
        return Ok(Reserved::Denied);
    }
    let id = slot.to_string();
    let owner = owner.to_string();
    // A lost network reply must not silently replace a saved code.
    let previous: Option<bool> = tx
        .query_row(
            "SELECT r.slot=?1 AND r.proof=?2 AND a.issuer=?3 AND a.permit=?4 AND a.card=?5
         FROM recovery r JOIN admissions a ON a.device=r.slot WHERE r.sealed IS NOT NULL",
            params![id, proof, owner, permit, card],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(same) = previous {
        return Ok(if same {
            Reserved::Reserved
        } else {
            Reserved::Busy
        });
    }
    if revision != delivery::latest(tx)? {
        return Ok(Reserved::Changed);
    }
    if !candidate::available(tx, &permit)?
        || !candidate::available(tx, &proof)?
        || !candidate::unused(tx, slot)?
    {
        return Ok(Reserved::Denied);
    }
    let count:usize=tx.query_row("SELECT (SELECT count(*) FROM admissions WHERE retired=0)+(SELECT count(*) FROM invitations)",[],|r|r.get(0))?;
    if count >= devices::LIMIT {
        return Ok(Reserved::Busy);
    }
    // No holder of the recovery code gets a bearer credential. In particular
    // neither the lookup permit nor the activation proof works on /v1/live.
    tx.execute(
        "INSERT INTO devices(device,credential) VALUES(?,randomblob(32))",
        [&id],
    )?;
    tx.execute(
        "INSERT INTO admissions(device,scope,epoch,issuer,permit,card) VALUES(?,?,?,?,?,?)",
        params![
            id,
            account.scope.to_string(),
            account.epoch.to_string(),
            owner,
            permit,
            card
        ],
    )?;
    tx.execute(
        "INSERT INTO recovery(slot,proof,sealed) VALUES(?,?,?)",
        params![id, proof, body],
    )?;
    Ok(Reserved::Reserved)
}

impl Log {
    pub fn recognizes_recovery(&self, auth: &Credential) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM recovery r JOIN admissions a ON r.slot=a.device
        WHERE (r.sealed IS NOT NULL AND a.permit=?1) OR (r.proof=?1 AND (r.sealed IS NOT NULL OR r.activated IS NOT NULL)))",[auth],|r|r.get(0))?)
    }

    pub fn recover(&mut self, auth: Credential, request: Request) -> Result<Reply> {
        if request.version != VERSION {
            return Ok(Reply::Denied);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account = request.ticket.stream;
        let permit = request.ticket.permit;
        if setup::personal(&tx, self.server)? != Some(account) {
            return Ok(Reply::Denied);
        }
        let reply = match request.action {
            Action::Read if auth == permit => {
                let text=tx.query_row("SELECT r.sealed FROM recovery r JOIN admissions a ON a.device=r.slot
                    JOIN devices d ON d.device=a.device WHERE a.permit=? AND r.sealed IS NOT NULL AND d.revoked=0 AND a.retired=0",
                    [permit],|r|r.get(0)).optional()?;
                text.map_or(Reply::Denied, Reply::Sealed)
            }
            Action::Claim {
                device,
                credential,
                known,
            } if known.valid() && !device.is_nil() => {
                claim(&tx, account, permit, auth, device, credential, known)?
            }
            _ => Reply::Denied,
        };
        tx.commit()?;
        Ok(reply)
    }
}

fn claim(
    tx: &Connection,
    account: Stream,
    permit: Credential,
    proof: Credential,
    device: Id,
    credential: Credential,
    known: devices::Revision,
) -> Result<Reply> {
    let state: Option<(String, Option<String>, bool)> = tx
        .query_row(
            "SELECT r.slot,r.activated,r.sealed IS NOT NULL AND a.retired=0 AND d.revoked=0
           FROM recovery r JOIN admissions a ON a.device=r.slot JOIN devices d ON d.device=a.device
           WHERE a.permit=? AND r.proof=?",
            params![permit, proof],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((slot, activated, live)) = state else {
        return Ok(Reply::Denied);
    };
    let id = device.to_string();
    if let Some(previous) = activated {
        let same=previous==id && tx.query_row("SELECT EXISTS(SELECT 1 FROM devices WHERE device=? AND credential=? AND revoked=0)",params![id,credential],|r|r.get::<_,bool>(0))?;
        return Ok(if same {
            Reply::Active(device)
        } else {
            Reply::Denied
        });
    }
    if !live || !candidate::unused(tx, device)? || !candidate::available(tx, &credential)? {
        return Ok(Reply::Denied);
    }
    let current = delivery::latest(tx)?;
    if current != known {
        if current.number > known.number
            && let Some(package) = delivery::current(tx)?
        {
            return Ok(Reply::NewKeys(package));
        }
        return Ok(Reply::Denied);
    }
    let scope = account.scope.to_string();
    tx.execute(
        "INSERT INTO devices(device,credential) VALUES(?,?)",
        params![id, credential],
    )?;
    tx.execute(
        "INSERT INTO members(device,scope) VALUES(?,?)",
        params![id, scope],
    )?;
    // Give the new device its own identity. An in-flight removal for the old
    // recipient set must fail even if the new device has already connected.
    tx.execute(
        "INSERT INTO admissions(device,scope,epoch,issuer,permit) VALUES(?,?,?,?,randomblob(32))",
        params![id, scope, account.epoch.to_string(), slot],
    )?;
    tx.execute(
        "UPDATE recovery SET sealed=NULL,activated=? WHERE slot=?",
        params![id, slot],
    )?;
    tx.execute(
        "UPDATE admissions SET card=NULL,retired=1 WHERE device=?",
        [&slot],
    )?;
    tx.execute("UPDATE devices SET revoked=1 WHERE device=?", [&slot])?;
    Ok(Reply::Active(device))
}
