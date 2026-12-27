use super::{
    Action, Candidate, Connection, Credential, Id, Invitation, Reply, Result, Ticket, cancel,
    params, valid_sealed,
};

pub(in crate::log) fn available(db: &Connection, secret: &Credential) -> Result<bool> {
    Ok(*secret != [0; 32]
        && db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM invitations WHERE permit=?1 OR credential=?1)
             AND NOT EXISTS(SELECT 1 FROM devices WHERE credential=?1)
             AND NOT EXISTS(SELECT 1 FROM retired_invites WHERE permit=?1)
             AND NOT EXISTS(SELECT 1 FROM recovery WHERE proof=?1)
             AND NOT EXISTS(SELECT 1 FROM admissions WHERE permit=?1)",
            [secret],
            |r| r.get::<_, bool>(0),
        )?)
}

pub(in crate::log) fn unused(db: &Connection, id: Id) -> Result<bool> {
    Ok(!id.is_nil()
        && db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM devices WHERE device=?1)
             AND NOT EXISTS(SELECT 1 FROM invitations WHERE candidate=?1)",
            [id.to_string()],
            |r| r.get::<_, bool>(0),
        )?)
}

pub(super) fn apply(
    db: &Connection,
    ticket: Ticket,
    offer: Invitation,
    person: Candidate,
) -> Result<Reply> {
    let setup = offer.issuer.is_none();
    if let Some(existing) = offer.applicant {
        return Ok(if existing != person {
            Reply::Denied
        } else if offer.grant.is_some() {
            Reply::Approved
        } else {
            Reply::Pending
        });
    }
    let valid = if setup {
        person.proof.is_empty()
    } else {
        valid_sealed(&person.proof, mellow_wire::link::MAX_SEALED)
    };
    if !valid || !available(db, &person.credential)? || !unused(db, person.device)? {
        return Ok(Reply::Denied);
    }
    // First setup has no vault to transfer. The browser has already
    // generated its own key before reserving this credential.
    let grant = setup.then_some("");
    db.execute(
        "UPDATE invitations SET candidate=?, credential=?, request=?, grant=? WHERE permit=?",
        params![
            person.device.to_string(),
            person.credential,
            person.proof,
            grant,
            ticket.permit
        ],
    )?;
    Ok(if setup {
        Reply::Approved
    } else {
        Reply::Pending
    })
}

pub(super) fn complete(
    db: &Connection,
    ticket: Ticket,
    offer: Invitation,
    action: Action,
) -> Result<Reply> {
    if let Action::Withdraw(_) = action {
        return cancel(db, ticket);
    }
    let Some(grant) = offer.grant else {
        return Ok(Reply::Pending);
    };
    if let Action::Collect(_) = action {
        return Ok(Reply::Grant(grant));
    }
    let Some(person) = offer.applicant else {
        return Ok(Reply::Denied);
    };
    if !matches!(action, Action::Activate(_)) {
        return Ok(Reply::Denied);
    }
    if db.query_row("SELECT count(*) FROM admissions WHERE retired=0", [], |r| {
        r.get::<_, usize>(0)
    })? >= mellow_wire::devices::LIMIT
    {
        return Ok(Reply::Busy);
    }
    // No sync access is possible until the new browser has stored its
    // keys. The admission record makes a lost activation reply retryable.
    let id = person.device.to_string();
    let scope = ticket.stream.scope.to_string();
    db.execute(
        "INSERT INTO devices(device,credential) VALUES(?,?)",
        params![id, person.credential],
    )?;
    db.execute(
        "INSERT INTO members(device,scope) VALUES(?,?)",
        params![id, scope],
    )?;
    db.execute(
        "INSERT INTO admissions(device,scope,epoch,issuer,permit) VALUES(?,?,?,?,?)",
        params![
            id,
            scope,
            ticket.stream.epoch.to_string(),
            offer.issuer.map(|d| d.to_string()),
            ticket.permit
        ],
    )?;
    db.execute("DELETE FROM invitations WHERE permit=?", [ticket.permit])?;
    Ok(Reply::Active(person.device))
}
