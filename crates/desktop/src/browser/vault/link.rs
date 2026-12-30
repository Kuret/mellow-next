//! Personal sync uses its own masked, modal input. In particular neither a
//! link nor an approval code passes through Finder, history or a web view.
use super::*;
use mellow_session::{DeviceLink, LinkCommand, LinkStep};

pub(super) struct LinkSheet {
    page: DeviceLink,
    qr: Option<Arc<RenderImage>>,
    digits: Option<Zeroizing<String>>,
    copied: bool,
}

impl LinkSheet {
    fn load(core: &Session) -> Option<Self> {
        let page = core.device_link().ok()?;
        if page.step == LinkStep::Unavailable {
            return None;
        }
        let qr = matches!(page.step, LinkStep::Share | LinkStep::BackupCode)
            .then(|| {
                let buffer = Zeroizing::new(core.device_link_qr(page.id.clone()).ok()?);
                let bitmap =
                    ::image::load_from_memory_with_format(&buffer, ::image::ImageFormat::Png)
                        .ok()?;
                // Grayscale pixels have identical R and B in GPUI's BGRA layout.
                mellow_desktop::page::image(
                    bitmap.width(),
                    bitmap.height(),
                    bitmap.into_rgba8().into_raw(),
                )
            })
            .flatten();
        let digits = if page.step == LinkStep::Verify {
            let raw = Zeroizing::new(core.device_link_text(page.id.clone()).ok()?);
            let (left, right) = raw.split_at_checked(4)?;
            Some(Zeroizing::new(format!("{left}  {right}")))
        } else {
            None
        };
        Some(Self {
            page,
            qr,
            digits,
            copied: false,
        })
    }

    pub(super) fn release(self, cx: &mut App) {
        if let Some(bitmap) = self.qr {
            cx.drop_image(bitmap, None);
        }
    }

    fn input(&self) -> Option<&'static str> {
        match self.page.step {
            LinkStep::Enter => Some("Setup, link or recovery code"),
            LinkStep::ServerEntry => Some("Server key change code"),
            LinkStep::Approve => Some("Verification digits"),
            _ => None,
        }
    }

    fn primary(&self) -> LinkCommand {
        match self.page.step {
            LinkStep::Enter | LinkStep::ServerEntry => LinkCommand::Review,
            LinkStep::ServerReview => LinkCommand::ConfirmServer,
            LinkStep::Linked => LinkCommand::Invite,
            LinkStep::Approve => LinkCommand::Approve,
            _ => LinkCommand::Next,
        }
    }
}

impl Browser {
    pub(in super::super) fn prompt_link(&mut self, command: Option<LinkCommand>, cx: &mut Cx) {
        if self.importing || self.sidebar.locked || self.core.is_isolated() || self.gate.is_some() {
            return;
        }
        self.dismiss();
        self.message = None;
        if !self.sidebar.paired && self.has_local_edits() {
            self.tell("Save your edits and close recovery copies before linking this device.");
        } else if let Some(link) = LinkSheet::load(&self.core) {
            let start = match command {
                Some(LinkCommand::Backup) => link.page.step == LinkStep::Linked,
                Some(LinkCommand::ChangeServer) => link.page.can_change_server,
                _ => false,
            };
            let mut gate = Gate::new(None, &self.composition, cx);
            gate.link = Some(Box::new(link));
            self.gate = Some(gate);
            if start {
                self.act_link(command, cx);
            } else {
                self.watch_link(cx);
            }
        } else {
            self.tell("Couldn’t open device setup.");
        }
        cx.notify();
    }

    fn watch_link(&self, cx: &mut Cx) {
        use mellow_session::LabError;
        let Some(gate) = &self.gate else { return };
        let Some(sheet) = &gate.link else { return };
        let step = sheet.page.step;
        if !matches!(step, LinkStep::Share | LinkStep::Verify | LinkStep::Sent) {
            return;
        }
        let id = sheet.page.id.clone();
        let visible = gate.input_target();
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let mut seconds = 3;
            // Each gate has a new input lifetime, including when a user
            // reopens the same invitation after leaving the window.
            let waiting = |browser: &Browser| {
                visible.upgrade().is_some()
                    && browser.activated
                    && !browser.sidebar.locked
                    && !browser.importing
            };
            for _ in 0..120 {
                worker.timer(Duration::from_secs(seconds)).await;
                let Ok(Some(core)) = this.read_with(cx, |browser, _| {
                    waiting(browser).then(|| browser.core.clone())
                }) else {
                    return;
                };
                let request = id.clone();
                let result = worker
                    .spawn(async move { core.link_ready(request, step) })
                    .await;
                match result {
                    Ok(false) => seconds = 5,
                    Err(LabError::LinkOffline | LabError::LinkBusy) => {
                        seconds = (seconds * 2).min(30);
                    }
                    Ok(true) => {
                        let _ = this.update(cx, |browser, cx| {
                            if waiting(browser) {
                                browser.act_link(Some(LinkCommand::Next), cx);
                            }
                        });
                        return;
                    }
                    Err(_) => return,
                }
            }
        })
        .detach();
    }

    pub(super) fn link_key(&mut self, key: &str, cmd: bool, cx: &mut Cx) {
        let Some(gate) = &self.gate else {
            return;
        };
        let Some(link) = &gate.link else {
            return;
        };
        match key {
            "escape" => self.cancel_gate(cx),
            _ if self.importing => {}
            "enter" => self.act_link(None, cx),
            "c" if cmd && matches!(link.page.step, LinkStep::Share | LinkStep::BackupCode) => {
                self.copy_link(cx)
            }
            _ if link.input().is_none() => {}
            "a" if cmd => gate.password.update(cx, |p, _| p.select()),
            "backspace" => gate.password.update(cx, |p, _| p.backspace()),
            "v" if cmd => self.paste_link(cx),
            _ if !cmd => return,
            _ => {}
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn paste_link(&mut self, cx: &mut Cx) {
        let Some(gate) = &mut self.gate else {
            return;
        };
        if self.importing || gate.link.as_ref().and_then(|l| l.input()).is_none() {
            return;
        }
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .map(Zeroizing::new);
        let Some(code) = text.as_ref().map(|t| t.trim()).filter(|v| {
            !v.is_empty() && v.len() <= 768 && v.is_ascii() && !v.chars().any(char::is_control)
        }) else {
            gate.error("Copy the code first.", cx);
            return;
        };
        gate.password.update(cx, |input, _| {
            input.select();
            input.insert(code, false);
        });
        cx.notify();
    }

    fn copy_link(&mut self, cx: &mut Cx) {
        let Some(gate) = &mut self.gate else {
            return;
        };
        let Some(link) = &mut gate.link else {
            return;
        };
        if self.importing || !matches!(link.page.step, LinkStep::Share | LinkStep::BackupCode) {
            return;
        }
        match self.core.device_link_text(link.page.id.clone()) {
            Ok(raw) => {
                link.copied = clipboard::write(&Zeroizing::new(raw));
                if !link.copied {
                    gate.error("Couldn’t copy the code.", cx);
                } else {
                    gate.password.update(cx, |field, _| field.error = None);
                }
            }
            Err(e) => gate.error(e.to_string(), cx),
        }
        cx.notify();
    }

    fn act_link(&mut self, explicit: Option<LinkCommand>, cx: &mut Cx) {
        if self.importing || self.sidebar.locked || self.core.is_isolated() {
            return;
        }
        if !self.sidebar.paired && self.has_local_edits() {
            self.cancel_gate(cx);
            self.tell("Save your edits and close recovery copies before linking this device.");
            return;
        }
        let Some(gate) = &mut self.gate else {
            return;
        };
        let Some(link) = &gate.link else {
            return;
        };
        if gate.password.read(cx).composing() {
            return;
        }
        let id = link.page.id.clone();
        let command = explicit.unwrap_or_else(|| link.primary());
        let saved = link.page.step == LinkStep::BackupCode;
        let value = gate.password.update(cx, |p, _| p.take());
        let core = self.core.clone();
        self.importing = true;
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let (result, next) = worker
                .spawn(async move {
                    let result = core.change_link(id, command, value.trim().to_owned());
                    let next = if matches!(result, Ok(Some(_))) {
                        None
                    } else {
                        LinkSheet::load(&core)
                    };
                    (result, next)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                // A window can lose focus or close while the relay responds.
                // Keep the durable checkpoint, never reopen a closed dialog.
                let visible = this.gate.as_ref().is_some_and(|g| g.link.is_some());
                if visible {
                    this.cancel_gate(cx);
                }
                if let Ok(Some(installed)) = result {
                    if this.has_local_edits() {
                        this.tell("Device connected. Save your edits and restart to open sync.");
                    } else {
                        this.install_profile(installed, cx);
                    }
                } else if result.is_ok() && command == LinkCommand::Cancel {
                    this.message = None;
                } else if result.is_ok()
                    && next
                        .as_ref()
                        .is_some_and(|l| l.page.step == LinkStep::Linked)
                {
                    if command == LinkCommand::ConfirmServer {
                        this.tell("Server key updated.");
                    } else if saved {
                        this.message = None;
                    } else {
                        this.tell("Device connected.");
                    }
                } else if let Some(link) = next.filter(|_| visible) {
                    let mut gate = Gate::new(None, &this.composition, cx);
                    let resume = result.is_ok();
                    if let Err(error) = result {
                        gate.error(error.to_string(), cx);
                    }
                    gate.link = Some(Box::new(link));
                    this.gate = Some(gate);
                    if resume {
                        this.watch_link(cx);
                    }
                } else if let Err(error) = result {
                    this.tell(error.to_string());
                } else {
                    this.tell("Open Sync to finish linking.");
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[derive(Clone, Copy)]
enum LinkAction {
    Dismiss,
    Paste,
    Copy,
    Submit,
    Change,
    Cancel,
}

impl LinkSheet {
    pub(super) fn view(&self, gate: &Gate, browser: &Browser, cx: &mut Cx) -> Div {
        use LinkAction::*;
        let busy = browser.importing;
        let p = browser.theme;
        let error = gate.password.read(cx).error.clone();
        let card = &self.page;
        let button = |label: String, action: LinkAction, cx: &mut Cx| {
            let primary = matches!(action, Submit);
            let enabled = !busy || matches!(action, Dismiss);
            center()
                .id(SharedString::from(label.clone()))
                .role(Role::Button)
                .aria_label(label.clone())
                .rounded(px(9.))
                .h(px(35.))
                .px(px(13.))
                .text_color(if primary { p.panel } else { p.sub })
                .when(primary, |b| b.bg(p.accent).font_weight(FontWeight::MEDIUM))
                .when(enabled, |b| {
                    b.cursor_pointer()
                        .hover(move |e| {
                            if primary {
                                e.opacity(0.9)
                            } else {
                                e.bg(p.hover)
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| match action {
                            Dismiss => this.cancel_gate(cx),
                            Paste => this.paste_link(cx),
                            Copy => this.copy_link(cx),
                            Submit => this.act_link(None, cx),
                            Change => this.act_link(Some(LinkCommand::ChangeServer), cx),
                            Cancel => this.act_link(Some(LinkCommand::Cancel), cx),
                        }))
                })
                .child(label)
        };
        let buttons = hbox()
            .w_full()
            .justify_between()
            .gap(px(7.))
            .child(
                hbox()
                    .when(self.input().is_some(), |b| {
                        b.child(button("Paste code".into(), Paste, cx))
                    })
                    .when(
                        matches!(card.step, LinkStep::Share | LinkStep::BackupCode),
                        |b| {
                            b.child(button(
                                if self.copied {
                                    "Code copied"
                                } else if card.step == LinkStep::BackupCode {
                                    "Copy recovery code"
                                } else {
                                    "Copy link code"
                                }
                                .into(),
                                Copy,
                                cx,
                            ))
                        },
                    ),
            )
            .child(button(
                if busy {
                    "Working…".into()
                } else {
                    card.primary.clone()
                },
                Submit,
                cx,
            ));
        let content = vbox()
            .id("device-link-scroll")
            .p(px(21.))
            .gap(px(14.))
            .overflow_y_scroll()
            .child(
                hbox()
                    .w_full()
                    .justify_between()
                    .child(
                        hbox()
                            .gap(px(10.))
                            .child(icon("link", 18.).text_color(p.accent))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(card.title.clone()),
                            ),
                    )
                    .child(button("Close".into(), Dismiss, cx)),
            )
            .when(!card.endpoint.is_empty(), |el| {
                // Show even a long relay hostname in full. Endpoints are ASCII.
                let address = card
                    .endpoint
                    .lines()
                    .flat_map(|line| line.as_bytes().chunks(43))
                    .map(|s| String::from_utf8_lossy(s))
                    .collect::<Vec<_>>()
                    .join("\n");
                el.child(
                    hbox()
                        .w_full()
                        .bg(p.field)
                        .rounded(px(10.))
                        .p(px(11.))
                        .gap(px(8.))
                        .child(icon("cloud", 17.).text_color(p.sub))
                        .child(div().text_size(px(13.)).line_height(px(18.)).child(address)),
                )
            })
            .child(
                div()
                    .w_full()
                    .text_color(p.sub)
                    .line_height(px(19.))
                    .child(card.detail.clone()),
            )
            .when_some(self.input(), |el, prompt| {
                el.child(gate.secret_field(browser, prompt, busy, cx))
            })
            .when_some(self.qr.clone(), |el, image| {
                el.child(center().w_full().child(img(image).size(px(222.))))
            })
            .when_some(self.digits.as_ref(), |el, digits| {
                el.child(
                    center()
                        .w_full()
                        .py(px(8.))
                        .text_size(px(30.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent)
                        .child(digits.to_string()),
                )
            })
            .when_some(error, |el, message| {
                el.child(div().text_color(p.danger).child(message))
            })
            .child(buttons)
            .when(card.can_change_server, |content| {
                content.child(center().w_full().child(button(
                    "Update server key…".into(),
                    Change,
                    cx,
                )))
            })
            .when(
                !card.id.is_empty()
                    && !matches!(card.step, LinkStep::Install | LinkStep::BackupCode),
                |el| {
                    let label = if matches!(
                        card.step,
                        LinkStep::First | LinkStep::Review | LinkStep::Restore
                    ) {
                        "Use a different code"
                    } else if matches!(
                        card.step,
                        LinkStep::BeforeBackup | LinkStep::ServerEntry | LinkStep::ServerReview
                    ) {
                        "Cancel"
                    } else {
                        "Cancel link"
                    };
                    el.child(center().w_full().child(button(label.into(), Cancel, cx)))
                },
            );
        center().absolute().inset_0().bg(rgba(0x12152662)).child(
            popup_card(p)
                .id("device-link-card")
                .role(Role::Dialog)
                .aria_label(card.title.clone())
                .w(px(438.))
                .max_w(relative(0.95))
                .max_h(relative(0.94))
                .overflow_hidden()
                .child(content),
        )
    }
}
