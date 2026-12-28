//! Personal device administration. The relay sees opaque recipient records,
//! a bounded encrypted key handoff and a public version per personal account.
use super::{Id, Stream};
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
pub const LIMIT: usize = 16;
pub const GENERATIONS: usize = 256;
pub const MAX_CARD: usize = 3800;
pub const MAX_PACKAGE: usize = super::MAX_FRAME - 2048;
pub const MAX_WRAPPED: usize = ((super::MAX_PAYLOAD + 42) * 4).div_ceil(3);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub number: u32,
    pub id: Id,
}

impl Revision {
    pub fn valid(self) -> bool {
        self.number as usize <= GENERATIONS && self.id.is_nil() == (self.number == 0)
    }

    pub fn succeeds(self, previous: Self) -> bool {
        self.valid()
            && previous.valid()
            && previous.number + 1 == self.number
            && self.id != previous.id
    }

    /// The original base64url records have no dots. After the first change,
    /// only a canonical positive number and a fresh UUID can label a record.
    pub fn split(encoded: &str) -> Option<(Self, &str)> {
        let Some((number, rest)) = encoded.split_once('.') else {
            return (encoded.len() <= super::MAX_PAYLOAD).then_some((Self::default(), encoded));
        };
        let (id, body) = rest.split_once('.')?;
        let revision = Self {
            number: number.parse().ok()?,
            id: id.parse().ok()?,
        };
        (revision.number != 0
            && revision.valid()
            && number == revision.number.to_string()
            && id == revision.id.simple().to_string()
            && !body.is_empty()
            && body.len() <= MAX_WRAPPED
            && !body.contains('.'))
        .then_some((revision, body))
    }

    pub fn prefix(self, body: &str) -> String {
        format!("{}.{}.{}", self.number, self.id.simple(), body)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub device: Id,
    pub issuer: Option<Id>,
    pub revoked: bool,
    pub card: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roster {
    pub revision: Revision,
    pub members: Vec<Member>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub revision: Revision,
    pub sealed: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    pub target: Id,
    pub expected: Revision,
    /// Exact list of surviving devices covered by the new package.
    pub remaining: Vec<Id>,
    pub package: Package,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u16,
    pub account: Stream,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Action {
    List,
    /// Read-only preflight by an existing device. Match the old public
    /// identity and every durable cursor before switching to a new pin.
    CheckServer {
        previous: crate::link::Credential,
        positions: Vec<crate::Position>,
    },
    Fetch,
    Remove(Removal),
    Reserve(crate::recovery::Create),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Reply {
    Devices(Roster),
    Current(Option<Package>),
    Removed(Revision),
    Reserved,
    Busy,
    Changed,
    Denied,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_and_rotated_records_are_unambiguous() {
        let first = Revision {
            number: 1,
            id: Id::new_v4(),
        };
        assert!(first.succeeds(Revision::default()));
        assert!(!first.succeeds(first));
        assert_eq!(
            Revision::split("ABC-_"),
            Some((Revision::default(), "ABC-_"))
        );
        let raw = first.prefix("sealed");
        assert_eq!(Revision::split(&raw), Some((first, "sealed")));
        for bad in [
            "0.no",
            "1..invalid",
            &format!("+{raw}"),
            &format!("0{raw}"),
            &format!("1.{}.b", first.id),
            &format!("{raw}.b"),
            &Revision::default().prefix("abc"),
            &first.prefix(""),
            &first.prefix(&"x".repeat(MAX_WRAPPED + 1)),
        ] {
            assert!(Revision::split(bad).is_none());
        }
    }
}
