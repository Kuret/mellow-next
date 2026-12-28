//! A protected browser has its own GPUI window, engine processes, callbacks,
//! clipboard commands, view state and Session. Only the opaque unlock prompt
//! is rendered in the ordinary browser.
mod clipboard;
mod link;
mod password;
mod view;
#[cfg(windows)]
mod windows;

use super::*;
use mellow_session::ProtectedEntry;
use password::Password;
use zeroize::Zeroizing;

pub(super) const TITLE: &str = "Protected Space · Mellow Next";

pub(super) struct Gate {
    entry: Option<ProtectedEntry>,
    title: String,
    snapshot: Option<std::path::PathBuf>,
    incoming: Option<(Arc<Session>, String)>,
    link: Option<Box<link::LinkSheet>>,
    password: Entity<Password>,
    first: Option<Zeroizing<String>>,
    ticket: Option<String>,
    _subscription: Subscription,
}

impl Gate {
    fn new(entry: Option<ProtectedEntry>, cx: &mut Cx) -> Self {
        let password = cx.new(|_| Password::default());
        let observer = cx.observe(&password, |_, _, cx| cx.notify());
        Self {
            entry,
            title: String::new(),
            snapshot: None,
            incoming: None,
            link: None,
            password,
            first: None,
            ticket: None,
            _subscription: observer,
        }
    }

    fn take(&mut self, cx: &mut Cx) -> Option<Zeroizing<String>> {
        if self.ticket.is_some() || self.password.read(cx).composing() {
            return None;
        }
        let value = self.password.update(cx, |input, _| input.take());
        if self.entry.is_some() {
            return Some(value);
        }
        if let Some(first) = self.first.take() {
            if first == value {
                return Some(first);
            }
            self.error("The passwords don’t match. Enter a new password.", cx);
        } else if value.trim().is_empty() || value.chars().count() < 15 {
            self.error("Choose a password of 15 to 256 characters.", cx);
        } else {
            self.first = Some(value);
            cx.notify();
        }
        None
    }

    fn error(&mut self, message: impl Into<String>, cx: &mut Cx) {
        self.ticket = None;
        self.password
            .update(cx, |input, _| input.error = Some(message.into()));
        cx.notify();
    }
}

impl Browser {
    pub(super) fn guard_window(&self, window: &mut Window, cx: &mut Cx) {
        cx.observe_window_activation(window, |this, w, cx| {
            if w.is_window_active() {
                this.activated = true;
            } else {
                this.deactivate(w, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(window, |this, visibility, w, cx| {
            if !visibility.is_visible() {
                this.deactivate(w, cx);
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            // Invalidate a password task even if the request outlives the window.
            let _ = this.core.lock_protected_spaces();
            this.release_gate(cx);
            this.dismiss_transfer();
            this.leave_partitions(cx);
            for (_, mut page) in this.pages.drain() {
                page.retire(cx);
            }
            isolated::clear_storage(&mut this.storage, cx);
            for (_, (_, icon)) in this.icons.drain() {
                cx.drop_image(icon, None);
            }
        })
        .detach();
    }

    fn deactivate(&mut self, window: &mut Window, cx: &mut Cx) {
        if let Some(page) = self.page_mut() {
            page.decline_capture();
        }
        self.switcher = None;
        if self.gate.is_some() {
            self.cancel_gate(cx);
        }
        if self.activated && self.core.is_protected() {
            self.close_protected(window, cx);
        }
    }

    pub(super) fn close_protected(&mut self, w: &mut Window, cx: &mut Cx) {
        debug_assert!(self.core.is_protected());
        let _ = self.core.lock();
        self.drop_all(cx);
        self.sidebar = self.core.sidebar();
        w.remove_window();
        cx.notify();
    }

    pub(super) fn guard_frame(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.core.protected_active() {
            self.close_protected(w, cx);
            return false;
        }
        if !w.is_window_active() {
            if self.activated {
                self.close_protected(w, cx);
            }
            return false;
        }
        self.activated = true;
        true
    }

    pub(super) fn guard_input(&self) -> impl IntoElement + use<> {
        let core = self.core.clone();
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                let click = core.clone();
                w.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() && !click.protected_input() {
                        cx.stop_propagation();
                    }
                });
                w.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                    if phase.capture() && !core.protected_input() {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn prompt(&mut self, entry: Option<ProtectedEntry>, cx: &mut Cx) {
        if self.core.is_isolated() || self.gate.is_some() {
            return;
        }
        let mut gate = Gate::new(entry, cx);
        if gate.entry.is_none() && matches!(self.editing, Some(Sheet::NewIsolated)) {
            match self.core.protected_title(self.field.line.text().to_owned()) {
                Ok(name) => gate.title = name,
                Err(error) => {
                    self.tell(error.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        self.dismiss();
        self.message = None;
        self.gate = Some(gate);
        cx.notify();
    }

    pub(super) fn prompt_keep(&mut self, url: String, entry: ProtectedEntry, cx: &mut Cx) {
        if self.preview_address() != Some(&url) {
            self.tell("The page changed. Choose Keep again for its current address.");
            return;
        }
        let Some(main) = self.ordinary_core().cloned() else {
            return;
        };
        self.dismiss();
        self.message = None;
        let mut gate = Gate::new(Some(entry), cx);
        gate.incoming = Some((main, url));
        self.gate = Some(gate);
        cx.notify();
    }

    pub(super) fn prompt_zen(
        &mut self,
        entry: Option<ProtectedEntry>,
        path: std::path::PathBuf,
        cx: &mut Cx,
    ) {
        if self.gate.is_some() || self.core.is_isolated() {
            return;
        }
        self.prompt(entry, cx);
        if let Some(gate) = &mut self.gate {
            gate.snapshot = Some(path);
        }
    }

    pub(super) fn release_gate(&mut self, cx: &mut App) {
        if let Some(gate) = self.gate.take() {
            if let Some(link) = gate.link {
                link.release(cx);
            } else if gate.ticket.is_some() {
                let root = gate
                    .incoming
                    .as_ref()
                    .map(|(main, _)| main)
                    .unwrap_or(&self.core);
                let _ = root.lock_protected_spaces();
            }
        }
    }

    fn cancel_gate(&mut self, cx: &mut Cx) {
        self.release_gate(cx);
        cx.notify();
    }

    pub(super) fn gate_key(&mut self, key: &str, cmd: bool, w: &mut Window, cx: &mut Cx) {
        let Some(gate) = &self.gate else { return };
        if gate.link.is_some() {
            self.link_key(key, cmd, cx);
            return;
        }
        match key {
            "escape" => self.cancel_gate(cx),
            _ if gate.ticket.is_some() => {}
            "enter" => self.submit_gate(w, cx),
            "backspace" => gate.password.update(cx, |p, _| p.backspace()),
            "a" if cmd => gate.password.update(cx, |p, _| p.select()),
            "v" if cmd => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let text = Zeroizing::new(text);
                    gate.password.update(cx, |p, _| p.insert(&text, false));
                }
            }
            _ if !cmd => return, // let the platform input service commit the text
            _ => {}
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn submit_gate(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(gate) = self.gate.as_mut() else {
            return;
        };
        let Some(mut value) = gate.take(cx) else {
            return;
        };
        let core = gate
            .incoming
            .as_ref()
            .map(|(main, _)| main)
            .unwrap_or(&self.core)
            .clone();
        let Ok(ticket) = core.begin_protected() else {
            self.cancel_gate(cx);
            return;
        };
        let entry = gate.entry.clone();
        let title = gate.title.clone();
        let snapshot = gate.snapshot.clone();
        let incoming = gate
            .incoming
            .as_ref()
            .zip(entry.as_ref())
            .map(|((_, url), entry)| (entry.label.clone(), url.clone()));
        gate.ticket = Some(ticket.clone());
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let attempt = ticket.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let password = std::mem::take(&mut *value);
                    match entry {
                        Some(entry) => core.open_protected(attempt, entry.id, password),
                        None => core.create_named_protected(attempt, title, password),
                    }
                })
                .await;
            let accepted = this
                .update_in(cx, |this, w, cx| {
                    let Some(gate) = &mut this.gate else {
                        return false;
                    };
                    if gate.ticket.as_ref() != Some(&ticket) || !w.is_window_active() {
                        return false;
                    }
                    if let Err(e) = &result {
                        gate.error(e.to_string(), cx);
                        return false;
                    }
                    let original = gate.incoming.take();
                    this.gate = None;
                    if let Some((main, url)) = original {
                        // Reject a redirect or POST while the password prompt was up.
                        if this.preview_address() != Some(&url)
                            || !this.ordinary_core().is_some_and(|s| Arc::ptr_eq(s, &main))
                        {
                            this.tell(
                                "The page changed. Choose Keep again for its current address.",
                            );
                            cx.notify();
                            return false;
                        }
                        this.end_preview(cx);
                    }
                    this.update_side(cx);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if let Ok(child) = result {
                if !accepted || !child.protected_active() {
                    let _ = child.lock();
                    return;
                }
                let session = child.clone();
                let Ok(opening) = cx.update(|_, cx| {
                    let opts = crate::window_options(cx, TITLE.to_owned(), false);
                    crate::open(cx, opts, move |w, cx| {
                        #[cfg(windows)]
                        let guarded = windows::protect(w);
                        cx.new(|cx| {
                            let mut browser =
                                Browser::new(session, Inbox::default(), snapshot, w, cx);
                            #[cfg(windows)]
                            if !guarded {
                                let _ = browser.core.lock();
                            }
                            if let Some((label, url)) = incoming {
                                browser.review_protected_link(label, url);
                            }
                            browser
                        })
                    })
                }) else {
                    let _ = child.lock();
                    return;
                };
                if opening.await.is_err() || !child.protected_active() {
                    let _ = child.lock();
                    let _ = this.update(cx, |this, cx| {
                        this.tell("Couldn’t open a protected window on this display.");
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}
