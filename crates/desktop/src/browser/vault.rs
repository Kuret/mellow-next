//! A password grants one isolated partition in the current window. Its
//! pages, storage, callbacks and Session move together when switching.
mod clipboard;
mod link;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use self::linux as system;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use self::macos as system;
mod password;
mod view;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use self::windows::Shield;

use super::*;
use mellow_session::ProtectedEntry;
use password::Password;
use zeroize::Zeroizing;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct Watch {
    pending: Arc<std::sync::atomic::AtomicBool>,
    _listener: system::Listener,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Watch {
    pub(super) fn start(root: &Arc<Session>, executor: &BackgroundExecutor) -> Self {
        let pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = pending.clone();
        let root = Arc::downgrade(root);
        let listener = system::listen(executor, move || {
            // Invalidate pending password checks and grants even when
            // the compositor has stopped asking for frames.
            flag.store(true, std::sync::atomic::Ordering::Release);
            if let Some(main) = root.upgrade() {
                let _ = main.lock_protected_spaces();
            }
        });
        Self {
            pending,
            _listener: listener,
        }
    }
}

pub(super) const TITLE: &str = "Protected Space · Mellow Next";

pub(super) struct Gate {
    entry: Option<ProtectedEntry>,
    title: String,
    snapshot: Option<Vec<std::path::PathBuf>>,
    incoming: Option<(Arc<Session>, String)>,
    link: Option<Box<link::LinkSheet>>,
    input: Arc<()>,
    password: Entity<Password>,
    first: Option<Zeroizing<String>>,
    remember_sites: bool,
    ticket: Option<String>,
    _subscription: Subscription,
}

impl Gate {
    pub(super) fn input_target(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.input)
    }

    fn new(entry: Option<ProtectedEntry>, ime: &preedit::Composition, cx: &mut Cx) -> Self {
        let input = Arc::new(());
        let password = cx.new(|_| Password::bound(Arc::downgrade(&input), ime.clone()));
        let observer = cx.observe(&password, |_, _, cx| cx.notify());
        Self {
            entry,
            title: String::new(),
            snapshot: None,
            incoming: None,
            link: None,
            input,
            password,
            first: None,
            remember_sites: false,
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
        self.remember_sites = false;
        self.password
            .update(cx, |input, _| input.error = Some(message.into()));
        cx.notify();
    }
}

impl Browser {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn check_device_lock(&mut self, cx: &mut Cx) {
        if self
            .login
            .pending
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.lock_session(cx);
        }
    }

    pub(super) fn lock_session(&mut self, cx: &mut Cx) {
        self.forget_passwords();
        self.release_gate(cx);
        self.expire_partitions(true, cx);
        cx.notify();
    }

    pub(super) fn guard_window(&self, window: &mut Window, cx: &mut Cx) {
        cx.observe_window_activation(window, |this, w, cx| {
            if w.is_window_active() {
                this.activated = true;
            } else {
                this.deactivate(w, cx, true);
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(window, |this, visibility, w, cx| {
            if !visibility.is_visible() {
                this.deactivate(w, cx, false);
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            // Invalidate a password task even if the request outlives the window.
            if let Some(main) = this.ordinary_core() {
                let _ = main.lock_protected_spaces();
            }
            this.forget_passwords();
            this.end_comparison(cx);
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

    fn deactivate(&mut self, window: &mut Window, cx: &mut Cx, allow_approval: bool) {
        cx.stop_active_drag(window);
        self.pause_passwords(allow_approval);
        self.pause_comparison();
        if let Some(page) = self.page_mut() {
            page.decline_capture();
        }
        self.switcher = None;
        if self.gate.is_some() {
            self.cancel_gate(cx);
        }
        if self.activated {
            self.activated = false;
            self.expire_partitions(true, cx);
        }
    }

    pub(super) fn guard_frame(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if !self.core.protected_active() {
            self.close_partition(cx);
            return false;
        }
        if !w.is_window_active() {
            if self.activated {
                self.close_partition(cx);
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
        if let Some(item) = &entry
            && self.enter_open_partition(&item.id, isolated::Entry::Select, cx)
        {
            return;
        }
        let mut gate = Gate::new(entry, &self.composition, cx);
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
        if self
            .open_spaces()
            .iter()
            .any(|sp| sp.kind == SpaceKind::Protected && sp.id == entry.id)
        {
            self.end_preview(cx);
            if self.enter_open_partition(&entry.id, isolated::Entry::ReviewLink, cx) {
                self.review_protected_link(entry.label, url);
            }
            return;
        }
        let mut gate = Gate::new(Some(entry), &self.composition, cx);
        gate.incoming = Some((main, url));
        self.gate = Some(gate);
        cx.notify();
    }

    pub(super) fn prompt_zen(
        &mut self,
        entry: Option<ProtectedEntry>,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Cx,
    ) {
        if self.gate.is_some() || self.core.is_isolated() {
            return;
        }
        self.prompt(entry, cx);
        if let Some(gate) = &mut self.gate {
            gate.snapshot = Some(paths);
        } else if self.core.is_protected() {
            self.review_zen(Some(paths), cx);
        }
    }

    pub(super) fn release_gate(&mut self, cx: &mut App) {
        if let Some(gate) = self.gate.take() {
            if let Some(link) = gate.link {
                link.release(cx);
            } else if let Some(ticket) = gate.ticket {
                let root = gate
                    .incoming
                    .as_ref()
                    .map(|(main, _)| main)
                    .unwrap_or(&self.core);
                let _ = root.cancel_protected(ticket);
            }
        }
    }

    fn cancel_gate(&mut self, cx: &mut Cx) {
        self.release_gate(cx);
        cx.notify();
    }

    fn toggle_site_storage(&mut self, cx: &mut Cx) {
        if let Some(gate) = &mut self.gate
            && gate.entry.is_none()
            && gate.first.is_some()
            && gate.ticket.is_none()
        {
            gate.remember_sites = !gate.remember_sites;
            cx.notify();
        }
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
            "s" if cmd => self.toggle_site_storage(cx),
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
        let remember = entry.is_none() && gate.remember_sites;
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
            let (result, save_failed) = cx
                .background_executor()
                .spawn(async move {
                    let password = std::mem::take(&mut *value);
                    let opened = match entry {
                        Some(entry) => core.open_protected(attempt, entry.id, password),
                        None => core.create_named_protected(attempt, title, password),
                    };
                    // A storage error must not prompt a second creation.
                    let failed = remember
                        && opened
                            .as_ref()
                            .is_ok_and(|child| child.change_site_storage(None, true).is_err());
                    (opened, failed)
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
                    let Ok(child) = &result else { return false };
                    if !child.protected_active() {
                        return false;
                    }
                    this.enter_kept_partition(child, cx);
                    if save_failed {
                        this.tell(
                            "Space created. Couldn’t save site data. Check Settings → Site data.",
                        );
                    }
                    if let Some(paths) = snapshot {
                        this.review_zen(Some(paths), cx);
                    }
                    if let Some((label, url)) = incoming {
                        this.review_protected_link(label, url);
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !accepted && let Ok(child) = result {
                let _ = child.lock();
            }
        })
        .detach();
    }
}
