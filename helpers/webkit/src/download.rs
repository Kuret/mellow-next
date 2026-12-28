//! Defer WebKit's destination decision until the shell accepts the offer.
//! The network request, including redirects and cookies, stays in WebKit.
use crate::Output;
use mellow_surface::{
    DOWNLOAD_LIMIT, DownloadCommand as Command, DownloadEvent as Event, DownloadFailure as Failure,
    DownloadId, DownloadOffer, WebEvent, download_name, stage_name, web_url,
};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use webkit6::{Download, WebView, glib, prelude::*};

pub struct Transfers {
    web: glib::WeakRef<WebView>,
    out: Output,
    enabled: bool,
    hidden: Cell<bool>,
    next: Cell<u32>,
    current: RefCell<Option<Pending>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Request,
    Offered,
    Accepted,
}

struct Pending {
    id: DownloadId,
    item: Download,
    path: PathBuf,
    stage: Stage,
    expected: Option<u64>,
    last: Instant,
    reported: Option<Instant>,
}

impl Pending {
    fn cleanup(&self) {
        if self.stage == Stage::Accepted {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn offer(&self, suggested: &str) -> Option<DownloadOffer> {
        let request = self.item.request()?;
        let response = self.item.response()?;
        let url = response.uri()?;
        let length = response.content_length();
        if request.http_method().as_deref() != Some("GET")
            || !web_url(&request.uri()?)
            || !web_url(&url)
            || response.status_code() != 200
            || length > DOWNLOAD_LIMIT
            || self.item.destination().is_some()
        {
            return None;
        }
        Some(DownloadOffer {
            id: self.id,
            url: url.to_string(),
            name: download_name(suggested),
            bytes: (length > 0).then_some(length),
        })
    }
}

impl Transfers {
    pub fn new(web: &WebView, out: Output, enabled: bool) -> Rc<Self> {
        Rc::new(Self {
            web: web.downgrade(),
            out,
            enabled,
            hidden: Cell::new(false),
            next: Cell::new(0),
            current: RefCell::new(None),
        })
    }

    pub fn owns(&self, web: &WebView) -> bool {
        self.web.upgrade().as_ref() == Some(web)
    }

    fn send(&self, event: Event) {
        self.out.send(WebEvent::Download(event));
    }

    fn allocate(&self, item: &Download) -> Option<DownloadId> {
        if !self.enabled || self.hidden.get() || self.current.borrow().is_some() {
            return None;
        }
        let id = DownloadId::new(self.next.get().checked_add(1)?)?;
        let path = std::env::current_dir()
            .ok()?
            .join("transfers")
            .join(stage_name(self.out.0, id));
        if path.to_str().is_none() || path.try_exists().ok()? {
            return None;
        }
        self.next.set(id.get());
        self.current.replace(Some(Pending {
            id,
            item: item.clone(),
            path,
            stage: Stage::Request,
            expected: None,
            last: Instant::now(),
            reported: None,
        }));
        Some(id)
    }

    pub fn start(self: &Rc<Self>, item: &Download) {
        let ticket = self.allocate(item);
        let owner = Rc::downgrade(self);
        // Always suppress the default handler. It would choose a path in
        // Downloads even for a request without a live, eligible tab.
        item.connect_decide_destination(move |_, name| {
            if let (Some(owner), Some(id)) = (owner.upgrade(), ticket) {
                owner.decide(id, name);
            }
            true
        });
        let Some(id) = ticket else {
            item.cancel();
            self.out.send(WebEvent::Refused);
            return;
        };
        item.set_allow_overwrite(false);
        let owner = Rc::downgrade(self);
        item.connect_received_data(move |item, _| {
            if let Some(owner) = owner.upgrade() {
                owner.progress(id, item.received_data_length());
            }
        });
        let owner = Rc::downgrade(self);
        item.connect_failed(move |_, _| {
            if let Some(owner) = owner.upgrade() {
                owner.finished(id, false);
            }
        });
        let owner = Rc::downgrade(self);
        item.connect_finished(move |_| {
            if let Some(owner) = owner.upgrade() {
                owner.finished(id, true);
            }
        });
    }

    fn decide(&self, id: DownloadId, name: &str) {
        let mut current = self.current.borrow_mut();
        let Some(job) = current.as_mut().filter(|job| job.id == id) else {
            return;
        };
        if let Some(offer) = job.offer(name)
            && job.stage == Stage::Request
            && !self.hidden.get()
        {
            job.expected = offer.bytes;
            job.stage = Stage::Offered;
            job.last = Instant::now();
            self.send(Event::Offer(offer));
        } else {
            drop(current);
            self.abort(Some(Failure::Interrupted));
        }
    }

    pub fn answer(&self, command: Command) {
        let mut current = self.current.borrow_mut();
        let Some(job) = current.as_mut() else { return };
        match command {
            Command::Accept(id)
                if job.id == id && job.stage == Stage::Offered && !self.hidden.get() =>
            {
                let item = job.item.clone();
                let path = job.path.clone();
                job.stage = Stage::Accepted;
                job.last = Instant::now();
                drop(current);
                // This is the supervisor's private directory, never the
                // user's destination or a name supplied by the site.
                item.set_destination(path.to_str().unwrap());
            }
            Command::Cancel(id) if job.id == id => {
                drop(current);
                self.abort(None);
            }
            _ => {}
        }
    }

    fn progress(&self, id: DownloadId, received: u64) {
        let mut current = self.current.borrow_mut();
        let Some(job) = current.as_mut().filter(|j| j.id == id) else {
            return;
        };
        if job.stage != Stage::Accepted || received > DOWNLOAD_LIMIT {
            drop(current);
            self.abort(Some(Failure::TooLarge));
            return;
        }
        job.last = Instant::now();
        if job
            .reported
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
        {
            job.reported = Some(job.last);
            self.send(Event::Progress { id, received });
        }
    }

    fn finished(&self, id: DownloadId, success: bool) {
        // WebKit emits finished after failed as well. A late signal from
        // a cancelled item cannot complete a subsequent download.
        let Some(job) = self.current.borrow_mut().take_if(|job| job.id == id) else {
            return;
        };
        let received = job.item.received_data_length();
        if success
            && job.stage == Stage::Accepted
            && received <= DOWNLOAD_LIMIT
            // WebKit can signal success at EOF even when a server closes
            // the connection partway through a declared response.
            && job.expected.is_none_or(|length| length == received)
            && job.item.destination().as_deref() == job.path.to_str()
            && job
                .path
                .symlink_metadata()
                .is_ok_and(|f| f.is_file() && f.len() == received)
        {
            self.send(Event::Complete { id, received });
        } else {
            self.failed(&job, Failure::Interrupted);
        }
    }

    fn failed(&self, job: &Pending, reason: Failure) {
        job.cleanup();
        if job.stage == Stage::Request {
            self.out.send(WebEvent::Refused);
        } else {
            self.send(Event::Failed { id: job.id, reason });
        }
    }

    fn abort(&self, reason: Option<Failure>) {
        // Cancellation can synchronously re-enter the signal handlers.
        let Some(job) = self.current.take() else {
            return;
        };
        job.item.cancel();
        if let Some(reason) = reason {
            self.failed(&job, reason);
        } else {
            job.cleanup();
        }
    }

    pub fn expire(&self) {
        if self
            .current
            .borrow()
            .as_ref()
            .is_some_and(|job| job.last.elapsed() >= Duration::from_secs(90))
        {
            self.abort(Some(Failure::Expired));
        }
    }

    pub fn hide(&self, hidden: bool) {
        self.hidden.set(hidden);
        if hidden
            && self
                .current
                .borrow()
                .as_ref()
                .is_some_and(|job| job.stage != Stage::Accepted)
        {
            self.abort(Some(Failure::Interrupted));
        }
    }

    pub fn close(&self) {
        self.hidden.set(true);
        self.abort(None);
    }
}
