use crate::{
    Output,
    filtering::{Blocking, Filtering},
    policy,
    rules::Key,
};
use anyhow::{Result, ensure};
use mellow_surface::{
    Button, Control, Edit, Input, Pointer, Size, WebAction as Action, WebEvent as Event, compare,
    web_url,
};
use std::{cell::Cell, rc::Rc};
use webkit6::{
    NetworkSession, Settings, UserContentInjectedFrames, UserContentManager, UserScript,
    UserScriptInjectionTime, WebView, gio, gtk, prelude::*,
};

pub const WORLD: &str = "MellowPage";
const EDITED: &str = r#"
(() => {
    let pending = false, dirty = false;
    function edited(e) {
        if (!e.isTrusted) return;
        dirty = true;
        if (!pending) {
            pending = true;
            window.webkit.messageHandlers.edited.postMessage(true);
            setTimeout(() => { pending = false; }, 100);
        }
    }
    function pointer(e) {
        if (e.isTrusted && e.pointerType === "mouse" && e.button === 0)
            window.webkit.messageHandlers.pointer.postMessage(e.type === "pointerdown");
    }
    addEventListener("pointerdown", pointer, true);
    addEventListener("pointerup", pointer, true);
    addEventListener("focusout", () => window.webkit.messageHandlers.blur.postMessage(true), true);
    addEventListener("input", edited, true);
    addEventListener("change", edited, true);
    // The page cache brings a document back with its draft, but its commit
    // looks like a new document. WebKit sends that commit before it fires
    // a persisted pageshow, so this report follows the restored address.
    // It says only that this frame was edited, never where or what.
    addEventListener("pageshow", e => {
        if (e.isTrusted && e.persisted && dirty)
            window.webkit.messageHandlers.edited.postMessage(true);
    }, true);
})();"#;

const SELECTION: &str = r#"
(() => {
    // This top-frame script also keeps the isolated world alive between
    // calls. A document restored from page cache retains its privacy mark.
    const marker = {document, privateFields: false};
    Object.defineProperty(globalThis, Symbol.for("app.mellownext.document"), {value: marker});
    let last = "", queued = false;
    function selected() {
        let node = document.activeElement;
        while (node?.shadowRoot?.activeElement) node = node.shadowRoot.activeElement;
        if (node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement) {
            if (marker.privateFields && node instanceof HTMLInputElement) return "";
            if (node.type === "password" || /password|one-time-code|cc-/i.test(node.autocomplete)) return "";
            return node.value.slice(node.selectionStart, node.selectionEnd);
        }
        if (node instanceof HTMLIFrameElement) return "";
        return String(getSelection() || "");
    }
    function report() {
        queued = false;
        let text = selected();
        if (text.length > 12288) text = "";
        if (last !== text) {
            last = text;
            webkit.messageHandlers.selection.postMessage(text);
        }
    }
    function schedule(){
        if (!queued) { queued = true; requestAnimationFrame(report); }
    }
    document.addEventListener("selectionchange", schedule, true);
    document.addEventListener("focusin", schedule, true);
    document.addEventListener("select", schedule, true);
})();"#;

fn controls(web: &WebView, out: Output, scale: Rc<Cell<f64>>) {
    web.connect_favicon_notify(move |web| {
        if let Some(texture) = web.favicon()
            && let Some(url) = web.uri().filter(|v| web_url(v))
        {
            let width = texture.width() as u32;
            let height = texture.height() as u32;
            if (1..=64).contains(&width) && (1..=64).contains(&height) {
                let mut bgra = vec![0; (width * height * 4) as usize];
                texture.download(&mut bgra, (width * 4) as usize);
                out.send(Event::Icon {
                    url: url.to_string(),
                    width,
                    height,
                    bgra,
                });
            }
        }
    });
    web.connect_enter_fullscreen(move |_| {
        out.send(Event::Fullscreen(true));
        false
    });
    web.connect_leave_fullscreen(move |_| {
        out.send(Event::Fullscreen(false));
        false
    });
    web.connect_mouse_target_changed(move |_, target, _| {
        let link = target.link_uri().filter(|u| web_url(u)).unwrap_or_default();
        out.send(Event::Hover(link.to_string()));
        out.send(Event::Cursor(if target.context_is_link() {
            Pointer::Hand
        } else if target.context_is_editable() {
            Pointer::Text
        } else {
            Pointer::Default
        }));
    });
    web.connect_context_menu(move |_, menu, target| {
        if let Some((x, y)) = menu.position() {
            let css = |v: i32| (f64::from(v) / scale.get()).round() as i32;
            out.send(Event::Context {
                x: css(x),
                y: css(y),
                link: target
                    .link_uri()
                    .filter(|u| web_url(u))
                    .unwrap_or_default()
                    .to_string(),
                editable: target.context_is_editable(),
                selection: target.context_is_selection(),
            });
        }
        true
    });
}

pub struct Page {
    out: Output,
    forms: Rc<crate::forms::Forms>,
    find: Option<crate::find::Find>,
    dropdown: crate::dropdown::Dropdown,
    ime: crate::input::Input,
    order: crate::input_order::InputOrder,
    inspector: Option<Rc<crate::inspector::Inspector>>,
    window: gtk::Window,
    web: WebView,
    pub transfers: Rc<crate::download::Transfers>,
    picker: Rc<crate::upload::Picker>,
    filtering: Rc<Filtering>,
    reader: crate::reader::Reader,
    navigation: Rc<std::cell::RefCell<policy::Navigation>>,
    scale: Rc<Cell<f64>>,
    zoom: u16,
    muted: bool,
    frozen: bool,
}

impl Page {
    pub fn new(
        namespace: &str,
        out: Output,
        session: &NetworkSession,
        blocking: Blocking,
        size: Size,
        files: bool,
    ) -> Result<Self> {
        let settings = Settings::builder()
            .allow_file_access_from_file_urls(false)
            .allow_universal_access_from_file_urls(false)
            .allow_top_navigation_to_data_urls(false)
            .javascript_can_access_clipboard(false)
            .javascript_can_open_windows_automatically(false)
            .enable_write_console_messages_to_stdout(false)
            .enable_developer_extras(false)
            .enable_fullscreen(true)
            // A canvas can supply a MediaStream without a capture device.
            // Device requests are still denied in the permission handler.
            .enable_media_stream(true)
            .enable_webrtc(false)
            .media_playback_requires_user_gesture(true)
            .build();
        let manager = UserContentManager::new();
        let filtering = Filtering::install(blocking, &manager, out)?;
        manager.connect_script_message_received(Some("windowGrip"), move |_, value| {
            if value.is_number() {
                let position = value.to_int32();
                if (0..=20012000).contains(&position) {
                    out.send(Event::WindowGrip {
                        x: (position % 10001) as u16,
                        y: (position / 10001) as u16,
                    });
                }
            }
        });
        ensure!(manager.register_script_message_handler("windowGrip", Some(WORLD)));
        manager.add_script(&UserScript::for_world(
            concat!(
                include_str!("../../../crates/surface/src/window-grip.js"),
                r#"
            addEventListener("mousedown", e=>mellowWindowGrip(e,window,(x,y)=>
                window.webkit.messageHandlers.windowGrip.postMessage(y*10001+x)),true);"#
            ),
            UserContentInjectedFrames::TopFrame,
            UserScriptInjectionTime::Start,
            WORLD,
            &[],
            &[],
        ));
        manager.connect_script_message_received(Some("selection"), move |_, value| {
            if !value.is_string() {
                return;
            }
            let text = value.to_str();
            out.send(Event::Selection(
                if text.len() <= mellow_surface::MAX_TEXT {
                    text.to_string()
                } else {
                    String::new()
                },
            ));
        });
        ensure!(
            manager.register_script_message_handler("selection", Some(crate::forms::WORLD)),
            "WebKit could not track selected text."
        );
        manager.add_script(&UserScript::for_world(
            SELECTION,
            UserContentInjectedFrames::TopFrame,
            UserScriptInjectionTime::Start,
            crate::forms::WORLD,
            &[],
            &[],
        ));
        manager.add_script(&UserScript::for_world(
            EDITED,
            UserContentInjectedFrames::AllFrames,
            UserScriptInjectionTime::Start,
            WORLD,
            &[],
            &[],
        ));
        let scale = Rc::new(Cell::new(f64::from(size.factor())));
        let web = WebView::builder()
            .network_session(session)
            .user_content_manager(&manager)
            .settings(&settings)
            .zoom_level(scale.get())
            .hexpand(true)
            .vexpand(true)
            .build();
        ensure!(
            web.network_session().as_ref() == Some(session),
            "WebKit did not attach the assigned session."
        );
        let forms = crate::forms::Forms::install(&web, out);
        let navigation = policy::install(&web, &manager, out, filtering.clone(), files)?;
        let edits = navigation.clone();
        manager.connect_script_message_received(Some("edited"), move |_, _| {
            edits.borrow_mut().edited();
            out.send(Event::Edited);
        });
        ensure!(
            manager.register_script_message_handler("edited", Some(WORLD)),
            "WebKit could not track form edits."
        );
        let order = crate::input_order::InputOrder::install(&web, &manager)?;
        let ime = crate::input::Input::install(&web, out, scale.clone());
        let stale = ime.clone();
        manager.connect_script_message_received(Some("blur"), move |_, _| stale.abandon());
        ensure!(
            manager.register_script_message_handler("blur", Some(WORLD)),
            "WebKit could not track focus changes."
        );
        controls(&web, out, scale.clone());
        let (width, height) = size.pixels().pair();
        let layer = gtk::Overlay::new();
        layer.set_child(Some(&web));
        let dropdown = crate::dropdown::Dropdown::install(&web, &layer);
        let window = gtk::Window::builder()
            .title(format!("{namespace}-{}", out.0))
            .decorated(false)
            .resizable(true)
            .default_width(width)
            .default_height(height)
            .build();
        let inspector = files
            .then(|| crate::inspector::Inspector::install(&web, &settings, &layer, &window, out))
            .flatten();
        if inspector.is_none() {
            window.set_child(Some(&layer));
        }
        window.present();
        web.grab_focus();
        Ok(Self {
            out,
            forms,
            find: crate::find::Find::install(&web, out),
            dropdown,
            ime,
            order,
            inspector,
            window,
            transfers: crate::download::Transfers::new(&web, out, files),
            reader: crate::reader::Reader::install(&web, &manager, out)?,
            picker: crate::upload::Picker::install(&web, &manager, navigation.clone(), out, files),
            web,
            filtering,
            navigation,
            scale,
            zoom: 100,
            muted: false,
            frozen: false,
        })
    }

    pub fn forms(&self, command: mellow_surface::forms::Command) {
        self.forms.command(
            &self.web,
            command,
            self.frozen || self.tools_focused() || self.dropdown.visible(),
        );
    }

    pub fn space(&self) -> Key {
        self.filtering.key()
    }

    pub fn load(&self, uri: &str) {
        self.forms.stop(&self.web);
        self.filtering.expect(uri);
        self.web.load_uri(uri);
    }

    // A native click can transfer focus. Let GTK apply the preceding
    // Wayland events before applying an edit from the control pipe.
    async fn settle_input(&self) -> bool {
        use webkit6::glib::{ControlFlow, future_with_timeout};
        if self.frozen || !self.web.is_mapped() {
            return false;
        }
        let document = self.order.document();
        let (send, receive) = async_channel::bounded(1);
        self.web.display().sync();
        // A tick can already be due for the previous frame. Let GDK run
        // its queued input sources before asking for the next one.
        webkit6::glib::timeout_future_with_priority(
            webkit6::glib::Priority::LOW,
            std::time::Duration::ZERO,
        )
        .await;
        let callback = self.web.add_tick_callback(move |_, _| {
            let _ = send.try_send(());
            ControlFlow::Break
        });
        if future_with_timeout(std::time::Duration::from_millis(250), receive.recv())
            .await
            .is_err()
        {
            callback.remove();
            return false;
        }
        if !self.order.wait(document).await {
            return false;
        }
        // The isolated world observes pointer events in the capture
        // phase. Wait for the default focus action to run in WebKit.
        matches!(
            future_with_timeout(
                std::time::Duration::from_millis(250),
                self.web.can_execute_editing_command_future("InsertText")
            )
            .await,
            Ok(Ok(()))
        ) && self.order.ready(document)
            && !self.dropdown.visible()
    }

    fn tools_focused(&self) -> bool {
        self.inspector.as_ref().is_some_and(|tools| tools.focused())
    }

    fn close_tools(&self) {
        if let Some(tools) = &self.inspector {
            tools.close();
        }
    }

    pub async fn settle_native(&self) {
        // The native option menu handles its own keyboard navigation.
        let ready = if self.frozen {
            false
        } else if self.dropdown.visible() || self.tools_focused() {
            true
        } else {
            // The click may itself open a select while we wait.
            self.settle_input().await || self.dropdown.visible()
        };
        if !ready {
            self.out.send(Event::InputInterrupted);
        }
        self.out
            .write(Some(mellow_surface::Packet::EditHandled(ready)));
    }

    pub async fn handle(&mut self, control: Control) {
        let out = self.out;
        let web = &self.web;
        match control {
            // WebKitGTK evaluates scripts with a temporary user gesture
            // and consumes activation afterwards, even for "1". A pulse
            // between mouse down and up must leave that click intact.
            // Validation crosses the web process without executing a
            // command. Only the round trip matters, not its enabled state.
            Control::Pulse {
                id, document: true, ..
            } => web.can_execute_editing_command(
                "InsertText",
                gio::Cancellable::NONE,
                move |response| {
                    if response.is_ok() {
                        out.send(Event::Pulse(id))
                    }
                },
            ),
            Control::Pulse { id, .. } => out.send(Event::Pulse(id)),
            Control::Inspector(id, command) => {
                self.forms.stop(web);
                if let Some(tools) = &self.inspector
                    && !self.frozen
                {
                    tools.command(id, command);
                } else {
                    out.send(Event::Inspector(
                        id,
                        mellow_surface::InspectorEvent::Unavailable,
                    ));
                }
            }
            Control::Upload(reply) => self.picker.answer(web, reply),
            Control::Download(reply) => self.transfers.answer(reply),
            Control::Freeze(hidden) => {
                self.frozen = hidden;
                self.transfers.hide(hidden);
                self.picker.hide(hidden);
                self.apply_sound();
                if hidden {
                    self.forms.stop(web);
                    self.reader.request(0);
                    self.close_tools();
                    self.ime.end(None, true);
                    self.dropdown.dismiss();
                    self.exit_fullscreen();
                }
            }
            Control::Input(Input::Resize(size)) => {
                self.dropdown.dismiss();
                self.scale.set(f64::from(size.factor()));
                self.apply_scale();
            }
            Control::Web(command) => {
                if matches!(
                    command,
                    Action::Focus(false)
                        | Action::Back
                        | Action::Forward
                        | Action::Reload { .. }
                        | Action::Stop
                        | Action::Shield(_)
                ) {
                    self.forms.stop(web);
                }
                let edit = command.edits_selection();
                let ready = !edit
                    || matches!(command, Action::Focus(false))
                    || (self.tools_focused() && matches!(command, Action::CancelComposition))
                    || (!self.dropdown.visible()
                        && !self.tools_focused()
                        && self.settle_input().await
                        && !self.tools_focused());
                if ready {
                    self.action(command)
                } else {
                    out.send(Event::InputInterrupted);
                }
                if edit {
                    out.write(Some(mellow_surface::Packet::EditHandled(ready)));
                }
            }
            _ => {}
        }
    }

    fn apply_sound(&self) {
        self.web.set_is_muted(self.muted || self.frozen);
        self.out.send(Event::Sound {
            requested: self.muted,
            hidden: self.frozen,
            muted: self.web.is_muted(),
        });
    }

    fn apply_scale(&self) {
        self.web
            .set_zoom_level(self.scale.get() * f64::from(self.zoom) / 100.);
        // Rapid changes can coalesce to the current viewport. Comparison
        // still needs a fresh frame before input can resume.
        self.web.queue_draw();
    }

    fn exit_fullscreen(&self) {
        self.navigation.borrow_mut().exit_fullscreen();
    }

    fn action(&mut self, command: Action) {
        let web = &self.web;
        let out = self.out;
        match command {
            Action::Accessibility(generation) => {
                self.reader
                    .request(if self.frozen { 0 } else { generation });
            }
            Action::Assist {
                generation,
                id,
                activate,
            } if !self.frozen
                && !self.tools_focused()
                && !self.dropdown.visible()
                && !web.is_loading() =>
            {
                self.reader.assist(generation, id, activate);
            }
            Action::Load(url) => self.load(&url),
            Action::OpenStopped(url) => {
                if self.filtering.confirm(&url) {
                    self.load(&url);
                }
            }
            Action::Stop if self.dropdown.visible() => self.dropdown.dismiss(),
            Action::Stop => web.stop_loading(),
            Action::Back => web.go_back(),
            Action::Forward => web.go_forward(),
            Action::Reload { fresh: true } => web.reload_bypass_cache(),
            Action::Reload { fresh: false } => web.reload(),
            Action::Find {
                text,
                forward,
                next,
            } => {
                if let Some(find) = &self.find {
                    find.search(text, forward, next);
                }
            }
            Action::Zoom(level) => {
                self.dropdown.dismiss();
                self.zoom = level;
                self.apply_scale();
            }
            Action::ExitFullscreen => self.exit_fullscreen(),
            Action::Focus(true) if self.dropdown.visible() || self.tools_focused() => {}
            Action::Focus(true) => {
                web.grab_focus();
            }
            Action::Focus(false) => {
                self.ime.end(None, true);
                self.dropdown.dismiss();
                GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE)
            }
            Action::Shield(active) => {
                if self.filtering.choose(active)
                    && !web.is_loading()
                    && web
                        .uri()
                        .is_some_and(|uri| self.navigation.borrow().can_reload(&uri))
                {
                    web.reload_bypass_cache();
                }
            }
            Action::Mute(muted) => {
                self.muted = muted;
                self.apply_sound();
            }
            Action::Compose {
                text,
                start,
                end,
                initial,
            } => self.ime.update(text, start, end, initial),
            Action::CommitComposition(text) => self.ime.end(Some(text), false),
            Action::FinishComposition => self.ime.end(None, false),
            Action::CancelComposition => self.ime.end(None, true),
            Action::Text(text) | Action::Paste(text) if !text.contains('\0') => {
                web.execute_editing_command_with_argument("InsertText", &text);
            }
            Action::Edit(edit) => web.execute_editing_command(match edit {
                Edit::SelectAll => "SelectAll",
                Edit::Copy => "Copy",
                Edit::Cut => "Cut",
                Edit::Undo => "Undo",
                Edit::Redo => "Redo",
            }),
            Action::Compare(probe) if self.dropdown.visible() => {
                out.send(Event::Compared(compare::Reply::stopped(
                    probe.id,
                    compare::Reason::Prompt,
                )));
            }
            Action::Compare(probe) => {
                let id = probe.id;
                self.navigation.borrow_mut().query(
                    format!("compare {}", probe.json()),
                    move |result| {
                        let reply = result
                            .as_deref()
                            .and_then(compare::Reply::parse)
                            .filter(|reply| reply.id() == id)
                            .unwrap_or_else(|| compare::Reply::stopped(id, compare::Reason::Page));
                        out.send(Event::Compared(reply));
                    },
                );
            }
            Action::Click {
                button: Button::Left,
                down: true,
                ..
            } => {
                web.grab_focus();
            }
            _ => {}
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.forms.stop(&self.web);
        self.close_tools();
        self.navigation.borrow_mut().disconnect();
        self.transfers.close();
        self.picker.hide(true);
        self.dropdown.dismiss();
        self.web.stop_loading();
        self.window.destroy();
    }
}
