//! One age identity per installation. The public recipient and platform
//! share an authenticated card. The server cannot edit it or transplant
//! a card from another stream or installation.
use super::{Generation, KeyHistory};
use crate::{
    Binding, Key,
    link::{Error, Platform, Result},
};
use age::{
    Encryptor,
    pq::{Identity, Recipient},
    secrecy::ExposeSecret,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use mellow_wire::{Id, Stream, devices::*};
use serde::{Deserialize, Serialize};
use std::io::Write;
use zeroize::{ZeroizeOnDrop, Zeroizing};

#[derive(Clone, Serialize, Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
pub(super) struct Installation {
    private: String,
    pub(super) card: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Card {
    platform: Platform,
    to: String,
}

fn context(binding: Binding) -> impl Serialize {
    ("device-recipient", VERSION, binding)
}

impl Installation {
    pub(super) fn new(key: &Key, binding: Binding, platform: Platform) -> Result<Self> {
        let identity = Identity::generate();
        let card = key
            .seal(
                context(binding),
                &Card {
                    platform,
                    to: identity.to_public().to_string(),
                },
            )
            .map_err(|_| Error::Invalid)?;
        if card.len() > MAX_CARD {
            return Err(Error::Invalid);
        }
        Ok(Self {
            private: identity.to_string().expose_secret().to_owned(),
            card,
        })
    }

    pub(super) fn validate(&self, key: &Key, binding: Binding) -> Result<()> {
        let (_, public) = recipient(key, binding, &self.card)?;
        let stored = self
            .private
            .parse::<Identity>()
            .map_err(|_| Error::Invalid)?;
        if stored.to_public() != public {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    pub(super) fn receive(
        &self,
        key: &Key,
        account: Stream,
        package: &Package,
    ) -> Result<KeyHistory> {
        if package.sealed.len() > MAX_PACKAGE
            || !package.revision.valid()
            || package.revision.number == 0
        {
            return Err(Error::Invalid);
        }
        let ciphertext: String = key
            .open(
                ("device-handoff", VERSION, account, package.revision),
                &package.sealed,
            )
            .map_err(|_| Error::Invalid)?;
        let encoded = B64.decode(ciphertext).map_err(|_| Error::Invalid)?;
        let identity = self
            .private
            .parse::<Identity>()
            .map_err(|_| Error::Invalid)?;
        let plain = Zeroizing::new(age::decrypt(&identity, &encoded).map_err(|_| Error::Invalid)?);
        let history: KeyHistory = serde_json::from_slice(&plain).map_err(|_| Error::Invalid)?;
        history.check()?;
        if history.revision() != package.revision {
            return Err(Error::Invalid);
        }
        Ok(history)
    }
}

pub(super) fn recipient(key: &Key, binding: Binding, card: &str) -> Result<(Platform, Recipient)> {
    if card.len() > MAX_CARD {
        return Err(Error::Invalid);
    }
    let metadata: Card = key
        .open(context(binding), card)
        .map_err(|_| Error::Invalid)?;
    let to = metadata.to.parse().map_err(|_| Error::Invalid)?;
    Ok((metadata.platform, to))
}

impl KeyHistory {
    pub(crate) fn next(&self) -> Result<Self> {
        if self.0.len() >= GENERATIONS {
            return Err(Error::Busy);
        }
        let mut next = self.clone();
        next.0
            .push(Generation(Id::new_v4(), Key::generate().encode()));
        Ok(next)
    }

    pub(super) fn extends(&self, prior: &Self) -> bool {
        self.0.starts_with(&prior.0)
    }

    pub(super) fn package(
        &self,
        key: &Key,
        account: Stream,
        remaining: &[Recipient],
    ) -> Result<Package> {
        if self.0.is_empty() || remaining.is_empty() || remaining.len() >= LIMIT {
            return Err(Error::Invalid);
        }
        let mut ciphertext = Vec::new();
        let encryptor =
            Encryptor::with_recipients(remaining.iter().map(|r| r as &dyn age::Recipient))
                .map_err(|_| Error::Invalid)?;
        let mut output = encryptor
            .wrap_output(&mut ciphertext)
            .map_err(|_| Error::Invalid)?;
        let text = Zeroizing::new(serde_json::to_vec(self).map_err(|_| Error::Invalid)?);
        output.write_all(&text).map_err(|_| Error::Invalid)?;
        output.finish().map_err(|_| Error::Invalid)?;
        let revision = self.revision();
        let sealed = key
            .seal(
                ("device-handoff", VERSION, account, revision),
                &B64.encode(ciphertext),
            )
            .map_err(|_| Error::Invalid)?;
        if sealed.len() > MAX_PACKAGE {
            return Err(Error::Invalid);
        }
        Ok(Package { revision, sealed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn account() -> Stream {
        Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        }
    }
    fn create(key: &Key, stream: Stream) -> (Installation, Recipient) {
        let user = Binding {
            device: Id::new_v4(),
            stream,
        };
        let identity = Installation::new(key, user, Platform::Linux).unwrap();
        identity.validate(key, user).unwrap();
        let swapped = Binding {
            device: Id::new_v4(),
            stream,
        };
        assert!(identity.validate(key, swapped).is_err());
        let (platform, to) = recipient(key, user, &identity.card).unwrap();
        assert_eq!(platform, Platform::Linux);
        (identity, to)
    }

    #[test]
    fn only_listed_installations_can_read_the_new_keys() {
        let stream = account();
        let root = Key::generate();
        let key = root.management(stream).unwrap();
        let (one, a) = create(&key, stream);
        let (two, b) = create(&key, stream);
        let (lost, _) = create(&key, stream);
        let original = KeyHistory::default();
        let newer = original.next().unwrap();
        let all = newer.next().unwrap();
        let mut package = all.package(&key, stream, &[a, b]).unwrap();
        assert!(one.receive(&key, stream, &package).unwrap() == all);
        assert!(two.receive(&key, stream, &package).unwrap().extends(&newer));
        assert!(!all.extends(&original.next().unwrap()));
        assert!(lost.receive(&key, stream, &package).is_err());
        assert!(one.receive(&key, account(), &package).is_err());
        assert!(one.receive(&root, stream, &package).is_err());
        package.revision.id = Id::new_v4();
        assert!(one.receive(&key, stream, &package).is_err());
    }

    #[test]
    fn largest_personal_handoff_fits_a_bounded_socket() {
        let stream = account();
        let key = Key::generate();
        let (me, first) = create(&key, stream);
        let mut recipients = vec![first];
        recipients.extend((2..LIMIT).map(|_| Identity::generate().to_public()));
        let mut history = KeyHistory::default();
        for _ in 0..GENERATIONS {
            history = history.next().unwrap();
        }
        assert!(history.next().is_err());
        let package = history.package(&key, stream, &recipients).unwrap();
        assert!(me.receive(&key, stream, &package).unwrap() == history);
        let ids = (0..recipients.len()).map(|_| Id::new_v4()).collect();
        let request = Request {
            version: VERSION,
            account: stream,
            action: Action::Remove(Removal {
                target: Id::new_v4(),
                expected: Revision {
                    number: 255,
                    id: Id::new_v4(),
                },
                remaining: ids,
                package,
            }),
        };
        assert!(serde_json::to_vec(&request).unwrap().len() < mellow_wire::MAX_FRAME);
        let grant = key.seal("link-grant", &history).unwrap();
        assert!(grant.len() + 512 < mellow_wire::link::MAX_GRANT);
    }
}
