//! One-use recovery of an ordinary vault. The printed code contains a lookup
//! permit and a separate encryption key. The relay never sees the latter.
//! Only the sealed record holds the activation proof and the private recipient
//! that can follow future key changes. It never contains a Space password.
use super::{DeviceError as Error, KeyHistory, Redirect, handoff::Installation};
use crate::{
    Binding, Client, Key, Profile,
    link::{self, Platform},
};
use mellow_wire::{
    Id, MAX_FRAME, devices,
    link::{LinkCode, ServerChange, Transport},
    recovery::*,
};
use serde::{Deserialize, Serialize};
use zeroize::{ZeroizeOnDrop, Zeroizing};
type Result<T> = std::result::Result<T, Error>;

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct Record {
    #[zeroize(skip)]
    slot: Id,
    proof: String,
    #[zeroize(skip)]
    installation: Installation,
    vault: String,
    #[zeroize(skip)]
    history: KeyHistory,
}

impl Record {
    fn open(code: &LinkCode, body: &str) -> Result<Self> {
        if body.len() > MAX_RECORD {
            return Err(Error::Invalid);
        }
        let data: Record = key(code)?
            .open(context(code), body)
            .map_err(|_| Error::RecoveryClosed)?;
        data.history.check().map_err(|_| Error::Invalid)?;
        code.transport()
            .credential(&data.proof)
            .ok_or(Error::Invalid)?;
        let management = Key::decode(&data.vault)
            .and_then(|k| k.management(code.stream))
            .map_err(|_| Error::Invalid)?;
        data.installation
            .validate(
                &management,
                Binding {
                    device: data.slot,
                    stream: code.stream,
                },
            )
            .map_err(|_| Error::Invalid)?;
        Ok(data)
    }

    fn extend(&mut self, code: &LinkCode, package: &devices::Package) -> Result<()> {
        let management = Key::decode(&self.vault)
            .and_then(|k| k.management(code.stream))
            .map_err(|_| Error::Invalid)?;
        let updated = self
            .installation
            .receive(&management, code.stream, package)
            .map_err(|_| Error::Invalid)?;
        if !updated.extends(&self.history) {
            return Err(Error::Invalid);
        }
        self.history = updated;
        Ok(())
    }
}

fn context(code: &LinkCode) -> impl Serialize + '_ {
    (
        "ordinary-vault-recovery",
        VERSION,
        &code.endpoint,
        code.ticket(),
    )
}

fn key(code: &LinkCode) -> Result<Key> {
    Key::decode(code.transfer_key().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)
}

/// Retained only inside the trusted device's encrypted link checkpoint.
/// An interrupted reservation can be repeated without replacing the code.
#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Backup {
    raw: String,
    #[zeroize(skip)]
    owner: Binding,
    #[zeroize(skip)]
    slot: Id,
    proof: String,
    #[zeroize(skip)]
    installation: Installation,
    ready: bool,
}

impl Backup {
    pub fn new(client: &Client) -> Result<Self> {
        let account = client.manage()?;
        Self::prepare(account.auth.binding, &account.endpoint(), &account.key)
    }

    fn prepare(owner: Binding, endpoint: &str, management: &Key) -> Result<Self> {
        let mode = Transport::parse(endpoint).ok_or(Error::Invalid)?;
        let permit = mode.issue();
        let transfer = Zeroizing::new(Key::generate().encode());
        let raw = LinkCode::new(endpoint, owner.stream, &permit, Some(&transfer))
            .and_then(|code| code.encode_recovery())
            .ok_or(Error::Invalid)?;
        let slot = Id::new_v4();
        let installation = Installation::new(
            management,
            Binding {
                device: slot,
                ..owner
            },
            Platform::Recovery,
        )
        .map_err(|_| Error::Invalid)?;
        Ok(Self {
            raw: raw.as_str().to_owned(),
            owner,
            slot,
            proof: mode.issue().as_str().to_owned(),
            installation,
            ready: false,
        })
    }

    pub fn slot(&self) -> Id {
        self.slot
    }

    pub fn code(&self) -> Option<&str> {
        self.ready.then_some(&self.raw)
    }

    pub async fn reserve(&mut self, client: &Client, profile: &Profile) -> Result<()> {
        let account = client.manage()?;
        let code = LinkCode::parse_recovery(&self.raw).ok_or(Error::Invalid)?;
        if self.owner != account.auth.binding
            || self.owner != profile.binding
            || code.endpoint != profile.endpoint
            || code.stream != self.owner.stream
        {
            return Err(Error::Changed);
        }
        let management = Key::decode(&profile.key)
            .and_then(|key| key.management(code.stream))
            .map_err(|_| Error::Invalid)?;
        self.installation
            .validate(
                &management,
                Binding {
                    device: self.slot,
                    ..self.owner
                },
            )
            .map_err(|_| Error::Invalid)?;
        account.read().await?;
        let request = self.request(&code, &profile.key, &account.history())?;
        match account.request(devices::Action::Reserve(request)).await? {
            devices::Reply::Reserved => {
                self.ready = true;
                Ok(())
            }
            devices::Reply::Busy => Err(Error::Reserved),
            _ => Err(Error::Invalid),
        }
    }

    fn request(&self, code: &LinkCode, vault: &str, keys: &KeyHistory) -> Result<Create> {
        let data = Record {
            slot: self.slot,
            proof: self.proof.clone(),
            installation: self.installation.clone(),
            vault: vault.to_owned(),
            history: keys.clone(),
        };
        let body = key(code)?
            .seal(context(code), &data)
            .map_err(|_| Error::Invalid)?;
        if body.len() > MAX_RECORD {
            return Err(Error::Full);
        }
        Ok(Create {
            revision: keys.revision(),
            slot: self.slot,
            permit: code.ticket().permit,
            proof: code
                .transport()
                .credential(&self.proof)
                .ok_or(Error::Invalid)?,
            card: self.installation.card.clone(),
            body,
        })
    }
}

async fn send(endpoint: &str, code: &LinkCode, token: &str, action: Action) -> Result<Reply> {
    let request = Request {
        version: VERSION,
        ticket: code.ticket(),
        action,
    };
    match link::remote::exchange(endpoint, "/v1/recovery", token, &request, MAX_FRAME).await {
        Ok(Reply::Denied) | Err(link::Error::Closed) => Err(Error::RecoveryClosed),
        Ok(reply) => Ok(reply),
        Err(link::Error::Offline) => Err(Error::Offline),
        Err(_) => Err(Error::Invalid),
    }
}

/// Keep this checkpoint on the new installation until its new OS-wrapped
/// profile is durable. A retry of Claim uses the original device and token.
#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Recovering {
    raw: String,
    #[serde(default)]
    #[zeroize(skip)]
    redirect: Redirect,
    token: String,
    #[zeroize(skip)]
    device: Id,
    #[zeroize(skip)]
    data: Option<Record>,
    active: bool,
}

impl Recovering {
    pub fn review(raw: &str) -> Option<Self> {
        let code = LinkCode::parse_recovery(raw)?;
        Some(Self {
            raw: raw.trim().to_owned(),
            redirect: Redirect::default(),
            token: code.transport().issue().as_str().to_owned(),
            device: Id::new_v4(),
            data: None,
            active: false,
        })
    }

    fn code(&self) -> Result<LinkCode> {
        LinkCode::parse_recovery(&self.raw).ok_or(Error::Invalid)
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
    pub fn can_cancel(&self) -> bool {
        self.data.is_none()
    }
    pub fn complete(&self) -> bool {
        self.active
    }

    pub async fn advance(&mut self) -> Result<()> {
        if self.active {
            return Ok(());
        }
        let code = self.code()?;
        let endpoint = self.redirect.address(&code).ok_or(Error::Invalid)?;
        let Some(record) = self.data.as_mut() else {
            let Reply::Sealed(body) = send(endpoint, &code, code.permit(), Action::Read).await?
            else {
                return Err(Error::Invalid);
            };
            self.data = Some(Record::open(&code, &body)?);
            return Ok(());
        };
        let known = record.history.revision();
        let action = Action::Claim {
            device: self.device,
            credential: code
                .transport()
                .credential(&self.token)
                .ok_or(Error::Invalid)?,
            known,
        };
        match send(endpoint, &code, &record.proof, action).await {
            Ok(Reply::Active(id)) if id == self.device => self.active = true,
            Ok(Reply::NewKeys(package)) if package.revision.number > known.number => {
                record.extend(&code, &package)?;
            }
            Err(Error::RecoveryClosed) => {
                // A definite refusal allows a stale checkpoint to be dismissed.
                self.data = None;
                return Err(Error::RecoveryClosed);
            }
            Err(e) => return Err(e),
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }

    pub fn finish(&self) -> Result<(Profile, &KeyHistory)> {
        if !self.active {
            return Err(Error::Changed);
        }
        let code = self.code()?;
        let data = self.data.as_ref().ok_or(Error::Invalid)?;
        Ok((
            Profile {
                endpoint: self.endpoint()?,
                token: self.token.clone(),
                binding: Binding {
                    device: self.device,
                    stream: code.stream,
                },
                key: data.vault.clone(),
            },
            &data.history,
        ))
    }
}
#[cfg(all(feature = "restore", target_os = "linux"))]
pub(crate) mod offline {
    use super::{Backup, Binding, Create, Key, KeyHistory, LinkCode, Record};
    use anyhow::{Context, Result, ensure};
    use mellow_relay::Archive;
    use zeroize::Zeroizing;

    /// A snapshot can outlive a key rotation. Only an unspent slot listed
    /// in this snapshot can open its current delivery package.
    pub(crate) fn read(archive: &Archive<'_>, code: &LinkCode) -> Result<(Key, KeyHistory)> {
        let mut data = Record::open(code, archive.sealed())
            .map_err(|_| anyhow::anyhow!("Could not open this backup with the recovery code."))?;
        let package = archive.package(
            data.slot,
            code.transport()
                .credential(&data.proof)
                .context("Invalid recovery credential.")?,
        )?;
        let current = package.as_ref().map(|p| p.revision).unwrap_or_default();
        if let Some(keys) = &package
            && keys.revision.number > data.history.revision().number
        {
            data.extend(code, keys)
                .map_err(|_| anyhow::anyhow!("Could not recover the delivery keys."))?;
        }
        ensure!(
            data.history.revision() == current,
            "Inconsistent delivery keys."
        );
        Ok((Key::decode(&data.vault)?, std::mem::take(&mut data.history)))
    }

    /// The new installation gets a fresh vault through the existing one-use
    /// recovery flow. No old credentials or recipients enter this account.
    pub(crate) fn create(
        owner: Binding,
        endpoint: &str,
        vault: &Key,
    ) -> Result<(Zeroizing<String>, Create)> {
        let backup = Backup::prepare(owner, endpoint, &vault.management(owner.stream)?)
            .map_err(|_| anyhow::anyhow!("Could not prepare a recovery code."))?;
        let code = LinkCode::parse_recovery(&backup.raw).context("Invalid new recovery code.")?;
        let request = backup
            .request(
                &code,
                &Zeroizing::new(vault.encode()),
                &KeyHistory::default(),
            )
            .map_err(|_| anyhow::anyhow!("Could not seal the new vault."))?;
        Ok((Zeroizing::new(backup.raw.clone()), request))
    }
}
