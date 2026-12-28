//! GTK queues pointer events for WebKit one at a time. InsertText takes
//! a separate IPC path and can overtake a click that's waiting on a busy
//! page. Observe the actual event in the private script world. No text,
//! field names or screen coordinates cross the boundary.
use super::page::WORLD;
use anyhow::{Result, ensure};
use std::{cell::Cell, rc::Rc, time::Duration};
use webkit6::{
    LoadEvent, UserContentManager, WebView, glib,
    gtk::{self, gdk},
    prelude::*,
};

#[derive(Default)]
struct Delivery {
    presses: Cell<u32>,
    releases: Cell<u32>,
    keys: Cell<u32>,
    document: Cell<u64>,
}

impl Delivery {
    fn counter(&self, pressed: bool) -> &Cell<u32> {
        if pressed {
            &self.presses
        } else {
            &self.releases
        }
    }

    fn queued(&self, pressed: bool) {
        let pending = self.counter(pressed);
        pending.set(pending.get().saturating_add(1));
    }

    fn received(&self, pressed: bool) {
        let pending = self.counter(pressed);
        pending.set(pending.get().saturating_sub(1));
    }

    // WebPageProxy forwards one queued key at a time. Each round trip
    // behind it lets WebKit dispatch the next. Count native events as an
    // upper bound, including those GTK consumes itself. No key data or
    // per-page keyboard listener is needed. Idle pages do no work.
    fn key(self: &Rc<Self>, web: &WebView, wake: &async_channel::Sender<()>) {
        let count = self.keys.get();
        self.keys.set(count.saturating_add(1));
        if count != 0 {
            return;
        }
        let pending = self.clone();
        let wake = wake.clone();
        let web = web.downgrade();
        let document = self.document.get();
        glib::spawn_future_local(async move {
            while pending.document.get() == document && pending.keys.get() != 0 {
                let Some(view) = web.upgrade() else { return };
                let result = view.can_execute_editing_command_future("InsertText");
                drop(view);
                if result.await.is_err() || pending.document.get() != document {
                    return;
                }
                pending.keys.set(pending.keys.get() - 1);
            }
            if pending.ready() {
                let _ = wake.try_send(());
            }
        });
    }

    fn reset(&self) {
        self.document.set(self.document.get().wrapping_add(1));
        self.presses.set(0);
        self.releases.set(0);
        self.keys.set(0);
    }

    fn ready(&self) -> bool {
        self.presses.get() == 0 && self.releases.get() == 0 && self.keys.get() == 0
    }
}

pub struct InputOrder {
    pending: Rc<Delivery>,
    changed: async_channel::Receiver<()>,
}

impl InputOrder {
    pub fn install(web: &WebView, manager: &UserContentManager) -> Result<Self> {
        let pending = Rc::new(Delivery::default());
        let (send, changed) = async_channel::bounded(1);
        let controller = gtk::EventControllerLegacy::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let native = pending.clone();
        let target = web.downgrade();
        let keyboard = send.clone();
        controller.connect_event(move |_, event| {
            if matches!(
                event.event_type(),
                gdk::EventType::KeyPress | gdk::EventType::KeyRelease
            ) && let Some(view) = target.upgrade()
            {
                native.key(&view, &keyboard);
            } else if let Some(button) = event.downcast_ref::<gdk::ButtonEvent>()
                && button.button() == 1
            {
                native.queued(event.event_type() == gdk::EventType::ButtonPress);
            }
            glib::Propagation::Proceed
        });
        web.add_controller(controller);
        let page = pending.clone();
        let wake = send.clone();
        manager.connect_script_message_received(Some("pointer"), move |_, value| {
            if value.is_boolean() {
                page.received(value.to_boolean());
                if page.ready() {
                    let _ = wake.try_send(());
                }
            }
        });
        ensure!(
            manager.register_script_message_handler("pointer", Some(WORLD)),
            "WebKit could not track focus changes."
        );
        // A native select can consume a release before it reaches the
        // document. While open it owns all input. Edits cannot cross it.
        let menu = pending.clone();
        let notify = send.clone();
        web.connect_show_option_menu(move |_, options, _| {
            let menu = menu.clone();
            let notify = notify.clone();
            options.connect_close(move |_| {
                menu.reset();
                let _ = notify.try_send(());
            });
            false
        });
        let navigation = pending.clone();
        web.connect_load_changed(move |_, stage| {
            if stage == LoadEvent::Committed {
                navigation.reset();
                let _ = send.try_send(());
            }
        });
        Ok(Self { pending, changed })
    }

    pub fn document(&self) -> u64 {
        self.pending.document.get()
    }

    pub fn ready(&self, document: u64) -> bool {
        self.document() == document && self.pending.ready()
    }

    pub async fn wait(&self, document: u64) -> bool {
        let wait = async {
            while self.document() == document && !self.pending.ready() {
                if self.changed.recv().await.is_err() {
                    return false;
                }
            }
            self.document() == document
        };
        glib::future_with_timeout(Duration::from_millis(450), wait)
            .await
            .unwrap_or(false)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipts_do_not_preapprove_future_or_unrelated_clicks() {
        let input = Delivery::default();
        input.received(false);
        input.queued(true);
        input.queued(false);
        input.queued(true);
        input.received(true);
        input.received(false);
        input.received(false);
        assert!(!input.ready());
        input.received(true);
        assert!(input.ready());
    }

    #[test]
    fn a_navigation_or_closed_menu_cancels_the_waiting_edit() {
        let input = InputOrder {
            pending: Rc::default(),
            changed: async_channel::bounded(1).1,
        };
        let before = input.document();
        input.pending.queued(true);
        input.pending.reset();
        assert!(!input.ready(before));
        assert!(input.ready(input.document()));
    }
}
