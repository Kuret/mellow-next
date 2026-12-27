//! Local only. The renderer never receives the chosen file or directory.
//! It can offer a suggested name and stage bytes under two numeric handles.
use super::{ViewId, web_url};
pub use mellow_address::{DOWNLOAD_LIMIT, download_name};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

pub type DownloadId = NonZeroU32;

pub fn stage_name(view: ViewId, id: DownloadId) -> String {
    format!("{view}-{id}.pending")
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DownloadCommand {
    Accept(DownloadId),
    Cancel(DownloadId),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DownloadOffer {
    pub id: DownloadId,
    pub url: String,
    pub name: String,
    pub bytes: Option<u64>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DownloadFailure {
    TooLarge,
    Expired,
    Interrupted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DownloadEvent {
    Offer(DownloadOffer),
    Progress {
        id: DownloadId,
        received: u64,
    },
    Complete {
        id: DownloadId,
        received: u64,
    },
    Failed {
        id: DownloadId,
        reason: DownloadFailure,
    },
}

impl DownloadEvent {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Offer(value) => {
                web_url(&value.url)
                    && value.name.len() <= 1024
                    && value.bytes.is_none_or(|bytes| bytes <= DOWNLOAD_LIMIT)
            }
            Self::Progress { received, .. } | Self::Complete { received, .. } => {
                *received <= DOWNLOAD_LIMIT
            }
            Self::Failed { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Packet, WebEvent};
    #[test]
    fn download_offers_are_bounded_web_resources() {
        let id = DownloadId::MIN;
        let mut offer = DownloadOffer {
            id,
            url: "https://water.example/map".into(),
            name: "../page.pdf".into(),
            bytes: None,
        };
        let legal = |o: DownloadOffer| WebEvent::Download(DownloadEvent::Offer(o)).valid();
        assert!(legal(offer.clone()));
        offer.bytes = Some(DOWNLOAD_LIMIT + 1);
        assert!(!legal(offer.clone()));
        offer.bytes = None;
        offer.url = "file:///tmp/one".into();
        assert!(!legal(offer.clone()));
        offer.url = "https://water.example/".into();
        offer.name = "x".repeat(1025);
        assert!(!legal(offer));
        assert!(serde_json::from_str::<DownloadCommand>(r#"{"Accept":0}"#).is_err());
        let mut bytes = vec![];
        let event = WebEvent::Download(DownloadEvent::Complete { id, received: 16 });
        Packet::Event(event.clone()).write(&mut bytes).unwrap();
        assert!(
            matches!(Packet::read(&mut bytes.as_slice()).unwrap(),Packet::Event(current) if current==event)
        );
        assert_eq!(stage_name(ViewId::MAX, id), "4294967295-1.pending");
    }
}
