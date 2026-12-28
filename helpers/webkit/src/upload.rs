//! Route a file request through the desktop review. Each path given to
//! WebKit is a copy in the supervisor's temporary per-view staging area.
use crate::{Output, page::WORLD};
use mellow_surface::{
    UploadEvent as Event, UploadId, UploadReply, UploadRequest, WebEvent, dialog_origin,
    upload_folder,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};
use webkit6::{
    FileChooserRequest, LoadEvent, UserContentInjectedFrames, UserContentManager, UserScript,
    UserScriptInjectionTime, WebView, gio, glib, prelude::*,
};

pub struct Picker {
    out: Output,
    hidden: Cell<bool>,
    next: Cell<u32>,
    current: RefCell<Option<Pending>>,
}

struct Pending {
    request: UploadRequest,
    chooser: FileChooserRequest,
    page: String,
    started: Instant,
    shown: bool,
}

impl Picker {
    pub fn install(
        web: &WebView,
        manager: &UserContentManager,
        out: Output,
        enabled: bool,
    ) -> Rc<Self> {
        let picker = Rc::new(Self {
            out,
            hidden: Cell::new(false),
            next: Cell::new(0),
            current: RefCell::new(None),
        });
        if enabled {
            manager.add_script(&UserScript::for_world(
                include_str!("upload.js"),
                UserContentInjectedFrames::TopFrame,
                UserScriptInjectionTime::Start,
                WORLD,
                &[],
                &[],
            ));
        }
        let owner = Rc::downgrade(&picker);
        web.connect_run_file_chooser(move |web, request| {
            if !enabled || !owner.upgrade().is_some_and(|p| p.start(web, request)) {
                request.cancel();
                out.send(WebEvent::Refused);
            }
            true
        });
        let owner = Rc::downgrade(&picker);
        web.connect_load_changed(move |_, stage| {
            if stage == LoadEvent::Started
                && let Some(p) = owner.upgrade()
            {
                p.cancel();
            }
        });
        let owner = Rc::downgrade(&picker);
        web.connect_uri_notify(move |web| {
            if let Some(p) = owner.upgrade()
                && p.current
                    .borrow()
                    .as_ref()
                    .is_some_and(|job| web.uri().as_deref() != Some(&job.page))
            {
                p.cancel();
            }
        });
        let owner = Rc::downgrade(&picker);
        web.connect_web_process_terminated(move |_, _| {
            if let Some(p) = owner.upgrade() {
                p.cancel();
            }
        });
        picker
    }

    fn start(self: &Rc<Self>, web: &WebView, chooser: &FileChooserRequest) -> bool {
        if self.hidden.get() || self.current.borrow().is_some() || !web.is_mapped() {
            return false;
        }
        let Some(page) = web.uri() else { return false };
        let Some(origin) = dialog_origin(&page) else {
            return false;
        };
        let Some(id) = self.next.get().checked_add(1).and_then(UploadId::new) else {
            return false;
        };
        self.next.set(id.get());
        let request = UploadRequest {
            id,
            origin,
            multiple: chooser.selects_multiple(),
        };
        self.current.replace(Some(Pending {
            request: request.clone(),
            chooser: chooser.clone(),
            page: page.to_string(),
            started: Instant::now(),
            shown: false,
        }));
        self.check(web, &request, None);
        let owner = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_secs(2), move || {
            let Some(p) = owner.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let current = p.current.borrow();
            let Some(job) = current.as_ref().filter(|j| j.request.id == id) else {
                return glib::ControlFlow::Break;
            };
            let limit = if job.shown { 180 } else { 4 };
            if job.started.elapsed() >= Duration::from_secs(limit) {
                drop(current);
                p.cancel();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        true
    }

    fn check(self: &Rc<Self>, web: &WebView, request: &UploadRequest, answer: Option<UploadReply>) {
        let id = request.id;
        let script = format!(
            "globalThis.mellowChoose({id}, {}, {})",
            request.multiple,
            answer.is_some()
        );
        let owner = Rc::downgrade(self);
        let weak = web.downgrade();
        web.evaluate_javascript(
            &script,
            Some(WORLD),
            None,
            gio::Cancellable::NONE,
            move |result| {
                let Some(p) = owner.upgrade() else { return };
                let mut current = p.current.borrow_mut();
                let Some(job) = current.as_mut().filter(|j| j.request.id == id) else {
                    return;
                };
                if !result.is_ok_and(|v| v.is_boolean() && v.to_boolean())
                    || !weak
                        .upgrade()
                        .is_some_and(|w| w.is_mapped() && w.uri().as_deref() == Some(&job.page))
                    || p.hidden.get()
                    || job.started.elapsed() >= Duration::from_secs(180)
                {
                    drop(current);
                    p.cancel();
                } else if let Some(reply) = answer {
                    drop(current);
                    p.finish(paths(p.out, reply));
                } else {
                    job.shown = true;
                    p.out
                        .send(WebEvent::Upload(Event::Show(job.request.clone())));
                }
            },
        );
    }

    pub fn hide(&self, hidden: bool) {
        self.hidden.set(hidden);
        if hidden {
            self.cancel();
        }
    }

    pub fn answer(self: &Rc<Self>, web: &WebView, reply: UploadReply) {
        let current = self.current.borrow();
        let Some(job) = current
            .as_ref()
            .filter(|j| j.request.id == reply.id && j.shown)
        else {
            return;
        };
        let request = job.request.clone();
        drop(current);
        if !reply.applies(&request) || reply.names.is_empty() || self.hidden.get() {
            self.cancel();
        } else {
            self.check(web, &request, Some(reply));
        }
    }

    fn cancel(&self) {
        self.finish(None);
    }

    fn finish(&self, paths: Option<Vec<String>>) {
        let Some(job) = self.current.take() else {
            return;
        };
        if job.shown {
            self.out.send(WebEvent::Upload(Event::Closed {
                id: job.request.id,
                selected: paths.is_some(),
            }));
        } else {
            self.out.send(WebEvent::Refused);
        }
        if let Some(names) = paths {
            self.out.send(WebEvent::Edited);
            job.chooser
                .select_files(&names.iter().map(String::as_str).collect::<Vec<_>>());
        } else {
            job.chooser.cancel();
        }
    }
}

fn paths(out: Output, reply: UploadReply) -> Option<Vec<String>> {
    let root = std::env::current_dir().ok()?.join("transfers");
    let folder = root.join(upload_folder(out.0, reply.id));
    if !root.symlink_metadata().ok()?.is_dir() || !folder.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    reply
        .names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let slot = folder.join(index.to_string());
            let file = slot.join(name);
            if !slot.symlink_metadata().ok()?.is_dir() || !file.symlink_metadata().ok()?.is_file() {
                return None;
            }
            Some(file.to_str()?.to_owned())
        })
        .collect()
}
