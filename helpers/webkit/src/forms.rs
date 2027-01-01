//! One isolated main-frame session per view. GTK does not identify a script
//! message's sending frame, so reports, offers and a confirmed login can only
//! arrive as results of our own main-frame invocations.
#[path = "../../../crates/desktop/src/page/webkit/sign_in.rs"]
mod sign_in;
use crate::Output;
use mellow_surface::{Packet, forms::Command};
pub use sign_in::WORLD;
use sign_in::{Call, Proof, Session};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use webkit6::{LoadEvent, WebView, gio, glib, prelude::*};

pub struct Forms {
    out: Output,
    stamp: Cell<u64>,
    committed: Cell<bool>,
    session: RefCell<Session>,
}

impl Forms {
    pub fn install(web: &WebView, out: Output) -> Rc<Self> {
        let this = Rc::new(Self {
            out,
            stamp: Cell::new(0),
            committed: Cell::new(false),
            session: RefCell::default(),
        });
        let owner = Rc::downgrade(&this);
        web.connect_load_changed(move |web, stage| {
            let Some(owner) = owner.upgrade() else { return };
            match stage {
                LoadEvent::Started | LoadEvent::Redirected => owner.leave(web),
                LoadEvent::Committed => {
                    owner.leave(web);
                    owner.stamp.set(owner.stamp.get().wrapping_add(1));
                    owner.committed.set(true);
                }
                _ => {}
            }
        });
        let owner = Rc::downgrade(&this);
        web.connect_load_failed(move |web, _, _, _| {
            if let Some(owner) = owner.upgrade() {
                owner.leave(web);
            }
            false
        });
        let owner = Rc::downgrade(&this);
        web.connect_web_process_terminated(move |_, _| {
            if let Some(owner) = owner.upgrade() {
                owner.committed.set(false);
                owner.session.borrow_mut().stop();
            }
        });
        let owner = Rc::downgrade(&this);
        web.connect_has_focus_notify(move |web| {
            if !web.has_focus()
                && let Some(owner) = owner.upgrade()
            {
                owner.stop(web);
            }
        });
        // A load announces itself through load-changed. Any other new address
        // of a committed document is a change inside that document. The
        // answer to this call always follows the address the helper reports.
        let owner = Rc::downgrade(&this);
        web.connect_uri_notify(move |web| {
            if let Some(owner) = owner.upgrade()
                && owner.committed.get()
            {
                let proof = owner.proof(web);
                let call = owner.session.borrow_mut().moved(proof);
                owner.send(web, call);
            }
        });
        let owner = Rc::downgrade(&this);
        web.connect_enter_fullscreen(move |web| {
            if let Some(owner) = owner.upgrade() {
                owner.stop(web);
            }
            false
        });
        this
    }

    fn leave(self: &Rc<Self>, web: &WebView) {
        self.committed.set(false);
        self.stop(web);
    }

    pub fn stop(self: &Rc<Self>, web: &WebView) {
        let call = self.session.borrow_mut().stop();
        self.send(web, call);
    }

    fn proof(&self, web: &WebView) -> Option<Proof> {
        if !self.committed.get()
            || !web.has_focus()
            || !web.is_mapped()
            || web.is_loading()
            || !web.is_web_process_responsive()
            || web.is_controlled_by_automation()
            || webkit6::prelude::WebViewExt::settings(web)?.enables_developer_extras()
            || !web.tls_info()?.1.is_empty()
        {
            return None;
        }
        let stamp = self.stamp.get();
        let proof = Proof::new(stamp, &web.main_resource()?.response()?.uri()?)?;
        (proof == Proof::new(stamp, &web.uri()?)?).then_some(proof)
    }

    pub fn command(self: &Rc<Self>, web: &WebView, command: Command, blocked: bool) {
        let proof = if blocked { None } else { self.proof(web) };
        let call = self.session.borrow_mut().command(command, proof);
        self.send(web, call);
    }

    fn send(self: &Rc<Self>, web: &WebView, call: Option<Call>) {
        let events = self.session.borrow_mut().drain();
        for event in events {
            self.out.write(Some(Packet::Forms(event)));
        }
        let Some(call) = call else { return };
        let args = glib::VariantDict::new(None);
        for (key, value) in call.arguments() {
            args.insert(key, value);
        }
        let owner = Rc::downgrade(self);
        let view = web.downgrade();
        let reply = call.reply;
        web.call_async_javascript_function(
            &call.body,
            Some(&args.end()),
            Some(WORLD),
            None,
            gio::Cancellable::NONE,
            move |answer| {
                let (Some(owner), Some(web)) = (owner.upgrade(), view.upgrade()) else {
                    return;
                };
                let text = answer.ok().filter(|v| v.is_string()).map(|v| v.to_str());
                let proof = owner.proof(&web);
                let next = owner
                    .session
                    .borrow_mut()
                    .complete(reply, text.as_deref(), proof);
                owner.send(&web, next);
            },
        );
    }
}
