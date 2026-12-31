//! Ordinary visits have their own encrypted log. They never enter the
//! sidebar model, its checkpoints or the list of closed tabs.
use crate::Key;
use anyhow::{Result, ensure};
use mellow_wire::{Envelope, Header, Id, MAX_PAYLOAD, VERSION};
use serde::{Deserialize, Serialize};

pub(crate) const BATCH: usize = 32;
// Times are UTC microseconds. Leave space for a delivery wrapper after a
// device rotation, including when a long title needs JSON escaping.
const END: i64 = 253_402_300_800_000_000;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VisitRecord {
    pub id: Id,
    pub micros: i64,
    pub url: String,
    pub title: String,
}

impl VisitRecord {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(!self.id.is_nil() && (1..END).contains(&self.micros));
        ensure!(self.title.len() <= 1024 && !self.title.chars().any(char::is_control));
        ensure!(!mellow_address::contains_device_code(&self.title));
        ensure!(mellow_address::parse_web(&self.url).is_some_and(|url| url.as_str() == self.url));
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum VisitEdit {
    Add(Vec<VisitRecord>),
    Clear { through: i64 },
}

impl VisitEdit {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Clear { through } => ensure!((1..END).contains(through)),
            Self::Add(batch) => {
                ensure!((1..=BATCH).contains(&batch.len()));
                for (i, item) in batch.iter().enumerate() {
                    item.validate()?;
                    ensure!(!batch[..i].iter().any(|other| other.id == item.id));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn seal(&self, key: &Key, header: Header) -> Result<Envelope> {
        self.validate()?;
        let sealed = key.seal(("visits", 1, header), self)?;
        ensure!(sealed.len() <= MAX_PAYLOAD / 2);
        Ok(Envelope { header, sealed })
    }

    pub(crate) fn open(key: &Key, item: &Envelope) -> Result<Self> {
        let header = item.header;
        ensure!(header.version == VERSION && header.counter != 0);
        ensure!(!header.author.is_nil() && !header.op.is_nil());
        let edit: Self = key.open(("visits", 1, header), &item.sealed)?;
        edit.validate()?;
        Ok(edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::Stream;

    #[test]
    fn only_the_same_vault_and_profile_can_replay_a_visit() -> Result<()> {
        let root = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let vault = Key::generate();
        let (stream, key) = vault.visit_stream(root)?;
        let (again, reader) = Key::decode(&vault.encode())?.visit_stream(root)?;
        assert_eq!(stream, again);
        assert_ne!(stream.scope, root.scope);
        let header = Header {
            stream,
            version: VERSION,
            author: Id::new_v4(),
            counter: 1,
            op: Id::new_v4(),
        };
        let item = VisitRecord {
            id: Id::new_v4(),
            micros: 123,
            url: "https://orchard.test/".into(),
            title: "Pear trees".into(),
        };
        let edit = VisitEdit::Add(vec![item.clone()]);
        let mut envelope = edit.seal(&key, header)?;
        assert_eq!(VisitEdit::open(&reader, &envelope)?, edit);
        assert!(VisitEdit::open(&vault, &envelope).is_err());
        let (other, wrong) = vault.visit_stream(Stream {
            epoch: Id::new_v4(),
            ..root
        })?;
        assert_ne!(stream, other);
        assert!(VisitEdit::open(&wrong, &envelope).is_err());
        envelope.header.op = Id::new_v4();
        assert!(VisitEdit::open(&reader, &envelope).is_err());
        assert!(
            VisitEdit::Add(vec![item.clone(), item.clone()])
                .seal(&key, header)
                .is_err()
        );
        for url in [
            "file:///tmp/x",
            "https://one:two@site.test/",
            "https://host.test/MELLOW-LINK-V1:abc",
        ] {
            assert!(
                VisitRecord {
                    url: url.into(),
                    ..item.clone()
                }
                .validate()
                .is_err()
            );
        }
        Ok(())
    }
}
