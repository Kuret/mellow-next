use super::{
    Check, Error, Grant, Platform, Profile, Result, binding, context, remote, transfer_key,
};
use crate::{
    Key,
    devices::{KeyHistory, Redirect},
};
use mellow_wire::{
    Id,
    link::{Action, Candidate, LinkCode, Reply, ServerChange},
};
use rand::{Rng, rngs::OsRng};
use serde::{Deserialize, Serialize};
use zeroize::ZeroizeOnDrop;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum JoinStage {
    Apply,
    Waiting,
    Activate,
    Complete,
    Cancelled,
}

/// Only saved inside the unpaired device's encrypted local records.
#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Joining {
    raw: String,
    #[serde(default)]
    #[zeroize(skip)]
    redirect: Redirect,
    #[zeroize(skip)]
    device: Id,
    token: String,
    vault: String,
    #[serde(default)]
    #[zeroize(skip)]
    history: KeyHistory,
    digits: String,
    proof: String,
    #[zeroize(skip)]
    stage: JoinStage,
}

impl Joining {
    pub fn new(raw: &str) -> Result<Self> {
        let code = LinkCode::parse(raw).ok_or(Error::Invalid)?;
        let mut joining = Self {
            raw: raw.trim().to_owned(),
            redirect: Redirect::default(),
            device: Id::new_v4(),
            token: code.transport().issue().as_str().to_owned(),
            vault: String::new(),
            history: KeyHistory::default(),
            digits: String::new(),
            proof: String::new(),
            stage: JoinStage::Apply,
        };
        if code.transfer_key().is_some() {
            let check = Check {
                digits: format!("{:08}", OsRng.gen_range(0..100_000_000u32)),
                platform: Platform::current(),
            };
            joining.proof = transfer_key(&code)?
                .seal(
                    ("link-request", context(&code, &joining.candidate(&code)?)),
                    &check,
                )
                .map_err(|_| Error::Invalid)?;
            joining.digits.clone_from(&check.digits);
        } else {
            // The very first browser creates the vault, never the relay.
            joining.vault = Key::generate().encode();
        }
        Ok(joining)
    }

    fn code(&self) -> Result<LinkCode> {
        LinkCode::parse(&self.raw).ok_or(Error::Invalid)
    }

    fn candidate(&self, code: &LinkCode) -> Result<Candidate> {
        Ok(Candidate {
            device: self.device,
            credential: code
                .transport()
                .credential(&self.token)
                .ok_or(Error::Invalid)?,
            proof: self.proof.clone(),
        })
    }

    pub fn first(&self) -> Result<bool> {
        Ok(self.code()?.transfer_key().is_none())
    }

    pub fn endpoint(&self) -> Result<String> {
        Ok(self
            .redirect
            .address(&self.code()?)
            .ok_or(Error::Invalid)?
            .to_owned())
    }
    pub fn server_destination(&self, change: &ServerChange) -> Option<String> {
        self.redirect.destination(&self.code().ok()?, change)
    }
    pub fn confirm_server(&mut self, change: &ServerChange) -> Result<()> {
        self.redirect
            .accept(&self.code()?, change)
            .ok_or(Error::Invalid)
    }
    pub fn stage(&self) -> JoinStage {
        self.stage
    }
    pub fn digits(&self) -> Option<&str> {
        (self.stage == JoinStage::Waiting).then_some(&self.digits)
    }

    fn receive(&mut self, code: &LinkCode, sealed: &str) -> Result<()> {
        let candidate = self.candidate(code)?;
        let reply: Grant = transfer_key(code)?
            .open(
                ("link-grant", context(code, &candidate), &candidate.proof),
                sealed,
            )
            .map_err(|_| Error::Invalid)?;
        if reply.digits != self.digits
            || reply.vault == self.token
            || reply.vault == code.permit()
            || Some(reply.vault.as_str()) == code.transfer_key()
        {
            return Err(Error::Invalid);
        }
        Key::decode(&reply.vault).map_err(|_| Error::Invalid)?;
        reply.history.check()?;
        self.history.clone_from(&reply.history);
        self.vault.clone_from(&reply.vault);
        self.stage = JoinStage::Activate;
        Ok(())
    }

    /// One transition per call. The caller must checkpoint Activate before
    /// requesting membership, including after an interrupted first setup.
    pub async fn advance(&mut self) -> Result<()> {
        let code = self.code()?;
        let endpoint = self.redirect.address(&code).ok_or(Error::Invalid)?;
        match self.stage {
            JoinStage::Apply => {
                let response = remote::send_at(
                    endpoint,
                    &code,
                    code.permit(),
                    Action::Apply(self.candidate(&code)?),
                )
                .await?;
                self.stage = match (code.transfer_key(), response) {
                    (None, Reply::Approved) => JoinStage::Activate,
                    (Some(_), Reply::Pending | Reply::Approved) => JoinStage::Waiting,
                    _ => return Err(Error::Invalid),
                };
            }
            JoinStage::Waiting => {
                match remote::send_at(endpoint, &code, &self.token, Action::Collect(self.device))
                    .await?
                {
                    Reply::Grant(sealed) => self.receive(&code, &sealed)?,
                    Reply::Pending => (),
                    _ => return Err(Error::Invalid),
                }
            }
            JoinStage::Activate => {
                Key::decode(&self.vault).map_err(|_| Error::Invalid)?;
                if remote::send_at(endpoint, &code, &self.token, Action::Activate(self.device))
                    .await?
                    != Reply::Active(self.device)
                {
                    return Err(Error::Invalid);
                }
                self.stage = JoinStage::Complete;
            }
            JoinStage::Complete => (),
            JoinStage::Cancelled => return Err(Error::Closed),
        }
        Ok(())
    }

    pub async fn cancel(&mut self) -> Result<()> {
        if self.stage == JoinStage::Complete {
            return Err(Error::Changed);
        }
        let code = self.code()?;
        let endpoint = self.redirect.address(&code).ok_or(Error::Invalid)?;
        match remote::send_at(endpoint, &code, &self.token, Action::Withdraw(self.device)).await {
            Ok(Reply::Cancelled) | Err(Error::Closed) => self.stage = JoinStage::Cancelled,
            Ok(Reply::Active(id)) if id == self.device && !self.vault.is_empty() => {
                self.stage = JoinStage::Complete
            }
            Ok(_) => return Err(Error::Invalid),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub fn history(&self) -> Result<&KeyHistory> {
        if self.stage != JoinStage::Complete {
            return Err(Error::Changed);
        }
        self.history.check()?;
        Ok(&self.history)
    }

    pub fn finish(&self) -> Result<Profile> {
        if self.stage != JoinStage::Complete {
            return Err(Error::Changed);
        }
        let code = self.code()?;
        Key::decode(&self.vault).map_err(|_| Error::Invalid)?;
        Ok(Profile {
            binding: binding(&code, self.device),
            endpoint: self.endpoint()?,
            token: self.token.clone(),
            key: self.vault.clone(),
        })
    }
}
