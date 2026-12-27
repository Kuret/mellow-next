//! Local consent belongs to the offering view. The ticket also identifies
//! that particular offer if a dialog outlives a tab or a change of profile.
use super::{App, Page, Signal};
use mellow_address::{download_name, parse_web};
use mellow_host::{
    DownloadCommand as Command, DownloadEvent as Event, DownloadFailure, DownloadId, DownloadOffer,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, TryRecvError},
    },
};

#[derive(Debug)]
pub struct Download {
    pub ticket: u64,
    pub name: String,
    pub origin: String,
    pub bytes: Option<u64>,
    pub received: u64,
    id: DownloadId,
    destination: Destination,
}

#[derive(Debug, Default)]
enum Destination {
    #[default]
    Unconfirmed,
    Downloads,
    Folder(PathBuf),
}

impl Download {
    fn new(offer: DownloadOffer) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let origin = parse_web(&offer.url)?.origin().ascii_serialization();
        Some(Self {
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
            name: download_name(&offer.name),
            origin,
            bytes: offer.bytes,
            id: offer.id,
            received: 0,
            destination: Destination::Unconfirmed,
        })
    }

    pub fn offered(&self) -> bool {
        matches!(self.destination, Destination::Unconfirmed)
    }
}

/// Keep publication independent of tab lifetime once all bytes have arrived.
pub struct Publication {
    pub file: Download,
    worker: mpsc::Receiver<Result<PathBuf, mellow_downloads::SaveError>>,
    cancel: Arc<AtomicBool>,
}

impl Publication {
    pub fn poll(&self) -> Option<Result<PathBuf, String>> {
        match self.worker.try_recv() {
            Ok(Ok(path)) => Some(Ok(path)),
            Ok(Err(err)) => Some(Err(err.to_string())),
            Err(TryRecvError::Disconnected) => Some(Err("Couldn’t save the download.".into())),
            Err(TryRecvError::Empty) => None,
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Page {
    pub fn accept_download(&mut self, ticket: u64, folder: Option<PathBuf>) -> bool {
        if !self.visible || self.preview || self.document.detached() {
            return false;
        }
        let Some(file) = self
            .download
            .as_mut()
            .filter(|v| v.ticket == ticket && v.offered())
        else {
            return false;
        };
        if !self
            .host
            .as_ref()
            .is_some_and(|host| host.download(Command::Accept(file.id)))
        {
            self.download = None;
            return false;
        }
        file.destination = match folder {
            Some(path) => Destination::Folder(path),
            None => Destination::Downloads,
        };
        self.keep_current();
        true
    }

    pub fn cancel_download(&mut self, ticket: u64) {
        if self.download.as_ref().is_some_and(|v| v.ticket == ticket) {
            self.drop_download();
        }
    }

    pub(super) fn drop_download(&mut self) {
        if let Some(file) = self.download.take()
            && let Some(host) = self.host.as_ref()
        {
            host.download(Command::Cancel(file.id));
        }
    }

    pub(super) fn receive_download(
        &mut self,
        event: Event,
        protected: bool,
        out: &mut Vec<Signal>,
        cx: &mut App,
    ) {
        let Some(host) = self.host.as_ref() else {
            return;
        };
        match event {
            Event::Offer(offer) => {
                let id = offer.id;
                if !protected
                    && self.visible
                    && !self.preview
                    && !self.document.detached()
                    && self.download.is_none()
                    && let Some(file) = Download::new(offer)
                {
                    if !self.document.has_committed() {
                        self.attachment = Some(file.ticket);
                        self.loading = false;
                    }
                    self.download = Some(file);
                    self.keep_current();
                    out.push(Signal::DownloadOffered);
                } else {
                    host.download(Command::Cancel(id));
                }
            }
            Event::Progress { id, received } => {
                if let Some(file) = self
                    .download
                    .as_mut()
                    .filter(|v| v.id == id && !v.offered())
                {
                    file.received = received;
                }
            }
            Event::Failed { id, reason } => {
                if self.download.as_ref().is_some_and(|v| v.id == id) {
                    self.download = None;
                    out.push(Signal::DownloadFailed(match reason {
                        DownloadFailure::TooLarge => {
                            "This file exceeds the 512 MiB download limit."
                        }
                        DownloadFailure::Expired => {
                            "The download expired. Open the link again to retry."
                        }
                        DownloadFailure::Interrupted => "The download was interrupted.",
                    }));
                }
            }
            Event::Complete { id, received } => {
                if !self
                    .download
                    .as_ref()
                    .is_some_and(|v| v.id == id && !v.offered())
                {
                    return;
                }
                let mut file = self.download.take().unwrap();
                file.received = received;
                let directory = match &file.destination {
                    Destination::Folder(path) => Some(path.clone()),
                    Destination::Downloads => None,
                    Destination::Unconfirmed => return,
                };
                let Ok(source) = host.take_download(id) else {
                    out.push(Signal::DownloadFailed(
                        "Couldn’t verify the downloaded file.",
                    ));
                    return;
                };
                let origin = file.origin.clone();
                let name = file.name.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                let stop = cancel.clone();
                let (send, worker) = mpsc::channel();
                cx.background_executor()
                    .spawn(async move {
                        let result = mellow_downloads::save(
                            source, received, &origin, &name, directory, &stop,
                        );
                        let _ = send.send(result);
                    })
                    .detach();
                out.push(Signal::Saving(Publication {
                    file,
                    worker,
                    cancel,
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reusing_a_view_id_cannot_answer_a_previous_offer() {
        let offer = DownloadOffer {
            id: DownloadId::MIN,
            name: "../location.url".into(),
            url: "https://water.example/private?token=redacted".into(),
            bytes: None,
        };
        let first = Download::new(offer.clone()).unwrap();
        let second = Download::new(offer).unwrap();
        assert_ne!(first.ticket, second.ticket);
        assert!(first.offered());
        assert_eq!(first.name, "location.bin");
        assert_eq!(first.origin, "https://water.example");
        assert!(!format!("{first:?}").contains("redacted"));
    }
}
