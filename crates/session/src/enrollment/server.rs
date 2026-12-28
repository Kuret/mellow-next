//! No server address is learned from a network response. Only the local
//! operator console can supply a replacement code. Review is local and
//! ephemeral, with a different action ID for the final confirmation.
use super::{
    DeviceError, DeviceLink, Id, JoinStage, LabError, LinkCommand, LinkStep, Pending, Result, Role,
    Session,
};
use mellow_wire::link::{ServerChange, Transport};

pub(super) fn source(
    paired: bool,
    endpoint: &str,
    pending: Option<&Pending>,
) -> Result<Option<String>> {
    let source = match (paired, pending.map(|p| &p.role)) {
        (true, None | Some(Role::Trusted(_))) => endpoint.to_owned(),
        // Once activation is complete, installation only writes local
        // files. The encrypted journal may already contain the address
        // that still needs to be saved in the OS-wrapped device profile.
        // Retry that write first, then move the installed device normally.
        (false, Some(Role::Recovering(state))) if !state.complete() => state.endpoint()?,
        (false, Some(Role::New(state)))
            if state.stage() != JoinStage::Complete && pending.is_some_and(|p| p.submitted) =>
        {
            state.endpoint()?
        }
        _ => return Ok(None),
    };
    Ok(Transport::direct_label(&source).map(|_| source))
}

pub(in crate::enrollment) struct Input<'a> {
    pub id: &'a str,
    pub command: LinkCommand,
    pub value: &'a str,
}

pub(crate) struct ServerPrompt {
    id: Id,
    original: String,
    enrollment: Option<Id>,
    proposed: Option<(ServerChange, String)>,
}

impl ServerPrompt {
    pub(super) fn matches(&self, source: &Option<String>, pending: Option<&Pending>) -> bool {
        source.as_ref() == Some(&self.original) && self.enrollment == pending.map(|p| p.id)
    }

    pub(super) fn page(&self) -> Result<DeviceLink> {
        let current = Transport::direct_label(&self.original).ok_or(LabError::ServerCode)?;
        let (step, title, endpoint, detail, primary) = if let Some((_, new)) = &self.proposed {
            let new = Transport::direct_label(new).ok_or(LabError::ServerCode)?;
            (
                LinkStep::ServerReview,
                "Change server key?",
                format!("Current\n{current}\nNew\n{new}"),
                "Compare the new address and server ID with those shown on your relay. Cancel if either differs. Existing devices stay linked. Pending link codes expire.",
                "Confirm server key change",
            )
        } else {
            (
                LinkStep::ServerEntry,
                "Update server key",
                current,
                "Use the code from your relay after changing its key. If this device missed an earlier key change, run server-code or server-qr with the server ID shown above.",
                "Review server key",
            )
        };
        Ok(DeviceLink {
            id: self.id.to_string(),
            step,
            endpoint,
            title: title.into(),
            detail: detail.into(),
            primary: primary.into(),
            can_change_server: false,
        })
    }
}

impl Session {
    pub(super) fn edit_server(
        &self,
        slot: &mut Option<ServerPrompt>,
        source: Option<String>,
        mut pending: Option<Pending>,
        input: Input<'_>,
    ) -> Result<()> {
        let Input { id, command, value } = input;
        let Some(prompt) = slot else {
            if command != LinkCommand::ChangeServer
                || pending
                    .as_ref()
                    .map(|p| p.id.to_string())
                    .unwrap_or_default()
                    != id
            {
                return Err(LabError::LinkChanged);
            }
            *slot = Some(ServerPrompt {
                id: Id::new_v4(),
                original: source.ok_or(LabError::LinkChanged)?,
                enrollment: pending.as_ref().map(|p| p.id),
                proposed: None,
            });
            return Ok(());
        };
        if prompt.id.to_string() != id || !prompt.matches(&source, pending.as_ref()) {
            return Err(LabError::LinkChanged);
        }
        if command == LinkCommand::Cancel {
            *slot = None;
            return Ok(());
        }
        if command == LinkCommand::Review && prompt.proposed.is_none() {
            let change = ServerChange::parse(value).ok_or(LabError::ServerCode)?;
            let address = match pending.as_ref().map(|p| &p.role) {
                Some(Role::Recovering(state)) => state.server_destination(&change),
                Some(Role::New(state)) => state.server_destination(&change),
                _ => self.client.server_destination(&change),
            }
            .ok_or(LabError::ServerCode)?;
            prompt.proposed = Some((change, address));
            prompt.id = Id::new_v4();
            return Ok(());
        }
        let Some((change, _)) = prompt
            .proposed
            .as_ref()
            .filter(|_| command == LinkCommand::ConfirmServer)
        else {
            return Err(LabError::LinkChanged);
        };
        if self.paired {
            let profile = self.device_profile().map_err(|_| LabError::Profile)?;
            if profile.endpoint != prompt.original {
                return Err(LabError::LinkChanged);
            }
            self._runtime
                .block_on(self.client.confirm_server(change))
                .map_err(|err| match err {
                    DeviceError::Invalid | DeviceError::Changed => LabError::ServerHistory,
                    other => other.into(),
                })?;
            // Approval retired any outstanding invitation at the relay.
            if pending.is_some() {
                let _ = self.clear_link();
            }
        } else {
            let draft = pending.as_mut().ok_or(LabError::LinkChanged)?;
            match &mut draft.role {
                Role::Recovering(state) => state.confirm_server(change)?,
                Role::New(state) => state.confirm_server(change)?,
                _ => return Err(LabError::LinkChanged),
            }
            draft.id = Id::new_v4();
            self.checkpoint_link(draft)?;
        }
        *slot = None;
        Ok(())
    }
}
