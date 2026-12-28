use super::{
    Binding, Error, Grant, Platform, Profile, Result, context, read_check, remote, transfer_key,
};
use crate::{Key, devices::KeyHistory};
use mellow_wire::link::{Action, Candidate, LinkCode, Reply};
use serde::{Deserialize, Serialize};
use zeroize::{ZeroizeOnDrop, Zeroizing};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum InviteStage {
    Offer,
    Waiting,
    Verify(Platform),
    Approved,
    Complete,
    Cancelled,
}

/// An invitation cannot be used from a different profile or endpoint.
#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Inviting {
    raw: String,
    #[zeroize(skip)]
    owner: Binding,
    #[zeroize(skip)]
    stage: InviteStage,
    #[zeroize(skip)]
    candidate: Option<Candidate>,
}

impl Inviting {
    pub fn new(profile: &Profile) -> Result<Self> {
        Key::decode(&profile.key).map_err(|_| Error::Invalid)?;
        let permit = mellow_wire::link::Transport::parse(&profile.endpoint)
            .ok_or(Error::Invalid)?
            .issue();
        let transfer = Zeroizing::new(Key::generate().encode());
        let code = LinkCode::new(
            &profile.endpoint,
            profile.binding.stream,
            &permit,
            Some(&transfer),
        )
        .ok_or(Error::Invalid)?;
        Ok(Self {
            raw: code.encode().as_str().to_owned(),
            owner: profile.binding,
            stage: InviteStage::Offer,
            candidate: None,
        })
    }

    fn code(&self, profile: &Profile) -> Result<LinkCode> {
        let code = LinkCode::parse(&self.raw).ok_or(Error::Invalid)?;
        if self.owner != profile.binding
            || code.stream != self.owner.stream
            || profile.endpoint != code.endpoint
        {
            return Err(Error::Changed);
        }
        Ok(code)
    }

    pub fn endpoint(&self) -> Result<String> {
        Ok(LinkCode::parse(&self.raw).ok_or(Error::Invalid)?.endpoint)
    }

    pub fn stage(&self) -> InviteStage {
        self.stage
    }
    pub fn share(&self) -> Option<&str> {
        (self.stage == InviteStage::Waiting).then_some(self.raw.as_str())
    }

    pub async fn advance(&mut self, profile: &Profile) -> Result<()> {
        let code = self.code(profile)?;
        let action = match self.stage {
            InviteStage::Offer => Action::Invite,
            InviteStage::Waiting | InviteStage::Verify(_) | InviteStage::Approved => {
                Action::Inspect
            }
            InviteStage::Complete | InviteStage::Cancelled => return Ok(()),
        };
        let response = remote::send(&code, &profile.token, action).await?;
        self.stage = match response {
            Reply::Pending if self.candidate.is_none() => InviteStage::Waiting,
            Reply::Review(peer) if !matches!(self.stage, InviteStage::Approved) => {
                if self.candidate.as_ref().is_some_and(|seen| seen != &peer)
                    || peer.device == profile.binding.device
                {
                    return Err(Error::Changed);
                }
                let check = read_check(&code, &peer)?;
                self.candidate = Some(peer);
                InviteStage::Verify(check.platform)
            }
            Reply::Approved if self.candidate.is_some() => InviteStage::Approved,
            Reply::Active(id) if self.candidate.as_ref().is_some_and(|c| c.device == id) => {
                InviteStage::Complete
            }
            _ => return Err(Error::Invalid),
        };
        Ok(())
    }

    fn authorize(
        &self,
        profile: &Profile,
        code: &LinkCode,
        digits: &str,
        history: &KeyHistory,
    ) -> Result<Action> {
        if !matches!(self.stage, InviteStage::Verify(_)) {
            return Err(Error::Changed);
        }
        let peer = self.candidate.as_ref().ok_or(Error::Changed)?;
        let check = read_check(code, peer)?;
        let digits = Zeroizing::new(
            digits
                .chars()
                .filter(|c| *c != ' ' && *c != '-')
                .collect::<String>(),
        );
        if check.digits != *digits {
            return Err(Error::Mismatch);
        }
        Key::decode(&profile.key).map_err(|_| Error::Invalid)?;
        history.check()?;
        let grant = Grant {
            history: history.clone(),
            digits: check.digits.clone(),
            vault: profile.key.clone(),
        };
        let grant = transfer_key(code)?
            .seal(("link-grant", context(code, peer), &peer.proof), &grant)
            .map_err(|_| Error::Invalid)?;
        Ok(Action::Approve {
            revision: history.revision(),
            candidate: peer.clone(),
            grant,
        })
    }

    /// The digits displayed by the other device are checked locally. No
    /// code guess or vault key is sent to the relay.
    pub async fn approve(&mut self, profile: &Profile, digits: &str) -> Result<()> {
        self.approve_with_history(profile, digits, &KeyHistory::default())
            .await
    }

    pub async fn approve_with_history(
        &mut self,
        profile: &Profile,
        digits: &str,
        history: &KeyHistory,
    ) -> Result<()> {
        let code = self.code(profile)?;
        let action = self.authorize(profile, &code, digits, history)?;
        self.stage = match remote::send(&code, &profile.token, action).await? {
            Reply::Approved => InviteStage::Approved,
            Reply::Active(id) if self.candidate.as_ref().is_some_and(|c| c.device == id) => {
                InviteStage::Complete
            }
            _ => return Err(Error::Invalid),
        };
        Ok(())
    }

    pub async fn cancel(&mut self, profile: &Profile) -> Result<()> {
        let code = self.code(profile)?;
        self.stage = match remote::send(&code, &profile.token, Action::Cancel).await {
            Ok(Reply::Cancelled) | Err(Error::Closed) => InviteStage::Cancelled,
            Ok(Reply::Active(id)) if self.candidate.as_ref().is_some_and(|c| c.device == id) => {
                InviteStage::Complete
            }
            Ok(_) => return Err(Error::Invalid),
            Err(error) => return Err(error),
        };
        Ok(())
    }
}
