//! One active download per local web view. The CEF callbacks always run on
//! the UI thread. Release locks before calling back into CEF.
use super::{State, WebEvent};
use cef::*;
use mellow_surface::{
    DOWNLOAD_LIMIT, DownloadCommand as Command, DownloadEvent as Event, DownloadFailure as Failure,
    DownloadId, DownloadOffer, download_name, stage_name, web_url,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Inbox {
    next: u32,
    hidden: bool,
    pending: Option<Pending>,
    canceled: Option<u32>,
}

struct Pending {
    id: DownloadId,
    item: u32,
    path: PathBuf,
    decision: Option<BeforeDownloadCallback>,
    transfer: Option<DownloadItemCallback>,
    last: Instant,
    received: u64,
}

impl Pending {
    fn cancel(self) {
        if let Some(callback) = self.transfer {
            callback.cancel();
        }
        // Dropping an unused BeforeDownloadCallback cancels the offer.
        let _ = std::fs::remove_file(self.path);
    }
}

impl State {
    fn can_offer_file(&self) -> bool {
        if !self.web || self.tools.is_some() || self.output.id.is_none() {
            return false;
        }
        let inbox = self.downloads.lock().unwrap();
        !inbox.hidden && inbox.pending.is_none()
    }

    fn offer(&self, item: &DownloadItem, name: &str, callback: &BeforeDownloadCallback) {
        let url = CefString::from(&item.url()).to_string();
        let initial = CefString::from(&item.original_url()).to_string();
        let total = item.total_bytes();
        let Some(view) = self.output.id else { return };
        if !self.can_offer_file()
            || item.is_valid() == 0
            || item.is_in_progress() == 0
            || !web_url(&url)
            || !web_url(&initial)
            || total > DOWNLOAD_LIMIT as i64
        {
            self.emit(WebEvent::Refused);
            return;
        }
        let Some(home) = std::env::var_os("MELLOW_HOST_HOME") else {
            return;
        };
        let mut inbox = self.downloads.lock().unwrap();
        let Some(id) = inbox.next.checked_add(1).and_then(DownloadId::new) else {
            return;
        };
        inbox.next = id.get();
        let path = PathBuf::from(home)
            .join("transfers")
            .join(stage_name(view, id));
        if path.exists() {
            return;
        }
        inbox.pending = Some(Pending {
            id,
            item: item.id(),
            path,
            decision: Some(callback.clone()),
            transfer: None,
            last: Instant::now(),
            received: 0,
        });
        drop(inbox);
        self.emit(WebEvent::Download(Event::Offer(DownloadOffer {
            id,
            url,
            name: download_name(name),
            bytes: (total > 0).then_some(total as u64),
        })));
    }

    pub(super) fn answer_download(&self, command: Command) {
        let mut inbox = self.downloads.lock().unwrap();
        let hidden = inbox.hidden;
        let Some(pending) = &mut inbox.pending else {
            return;
        };
        match command {
            Command::Accept(id) if pending.id == id && !hidden => {
                let Some(callback) = pending.decision.take() else {
                    return;
                };
                let path = CefString::from(pending.path.to_string_lossy().as_ref());
                pending.last = Instant::now();
                drop(inbox);
                callback.cont(Some(&path), 0);
            }
            Command::Cancel(id) | Command::Accept(id) if pending.id == id => {
                drop(inbox);
                self.abort_download(None);
            }
            _ => {}
        }
    }

    pub(super) fn abort_download(&self, reason: Option<Failure>) {
        let mut inbox = self.downloads.lock().unwrap();
        let Some(pending) = inbox.pending.take() else {
            return;
        };
        inbox.canceled = Some(pending.item);
        drop(inbox);
        let id = pending.id;
        pending.cancel();
        if let Some(reason) = reason {
            self.emit(WebEvent::Download(Event::Failed { id, reason }));
        }
    }

    pub(super) fn hide_downloads(&self, hidden: bool) {
        let mut inbox = self.downloads.lock().unwrap();
        inbox.hidden = hidden;
        if hidden && inbox.pending.as_ref().is_some_and(|p| p.decision.is_some()) {
            drop(inbox);
            self.abort_download(Some(Failure::Expired));
        }
    }

    pub(super) fn expire_download(&self) {
        let expired = self
            .downloads
            .lock()
            .unwrap()
            .pending
            .as_ref()
            .is_some_and(|p| p.last.elapsed() >= Duration::from_secs(90));
        if expired {
            self.abort_download(Some(Failure::Expired));
        }
    }

    fn update_download(&self, item: &DownloadItem, callback: Option<&mut DownloadItemCallback>) {
        if item.is_valid() == 0 {
            return;
        }
        let mut inbox = self.downloads.lock().unwrap();
        let native_id = item.id();
        if inbox.canceled == Some(native_id) {
            if item.is_in_progress() == 0 {
                inbox.canceled = None;
            } else if let Some(callback) = callback {
                drop(inbox);
                callback.cancel();
            }
            return;
        }
        let Some(pending) = inbox.pending.as_mut().filter(|p| p.item == native_id) else {
            return;
        };
        let id = pending.id;
        let received = item.received_bytes().max(0) as u64;
        if let Some(callback) = callback {
            pending.transfer = Some(callback.clone());
        }
        if received > DOWNLOAD_LIMIT || item.total_bytes() > DOWNLOAD_LIMIT as i64 {
            drop(inbox);
            self.abort_download(Some(Failure::TooLarge));
        } else if item.is_complete() != 0 && pending.decision.is_none() {
            inbox.pending = None;
            drop(inbox);
            self.emit(WebEvent::Download(Event::Complete { id, received }));
        } else if item.is_in_progress() == 0 {
            let path = pending.path.clone();
            inbox.pending = None;
            drop(inbox);
            let _ = std::fs::remove_file(path);
            self.emit(WebEvent::Download(Event::Failed {
                id,
                reason: Failure::Interrupted,
            }));
        } else if pending.decision.is_none()
            && received > pending.received
            && pending.last.elapsed() >= Duration::from_millis(150)
        {
            pending.last = Instant::now();
            pending.received = received;
            drop(inbox);
            self.emit(WebEvent::Download(Event::Progress { id, received }));
        }
    }
}

wrap_download_handler! {
    pub(super) struct Downloads { state: Arc<State> }
    impl DownloadHandler {
        fn can_download(&self, _browser:Option<&mut Browser>,url:Option<&CefString>,method:Option<&CefString>)->i32{
            if self.state.can_offer_file() && method.is_some_and(|method|method.to_string()=="GET") &&
                url.is_some_and(|url|web_url(&url.to_string())) {return 1;}
            self.state.emit(WebEvent::Refused);
            0
        }

        fn on_before_download(&self,_browser:Option<&mut Browser>,item:Option<&mut DownloadItem>,
            name:Option<&CefString>,callback:Option<&mut BeforeDownloadCallback>)->i32{
            if let (Some(item),Some(callback))=(item,callback){
                self.state.offer(item,&name.map(ToString::to_string).unwrap_or_default(),callback);
            }
            1
        }

        fn on_download_updated(&self,_browser:Option<&mut Browser>,item:Option<&mut DownloadItem>,callback:Option<&mut DownloadItemCallback>){
            if let Some(item)=item{self.state.update_download(item,callback);}
        }
    }
}
