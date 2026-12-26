use gpui::{Image, ImageFormat, prelude::*, *};
use mellow_session::{Action as Edit, Row, Session, Sidebar};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

mod panes;

const INK: u32 = 0x20382f;
const PAPER: u32 = 0xfcfaf4;
const GREEN: u32 = 0x205748;
const MINT: u32 = 0xdaf1ba;
const QUIET: u32 = 0x5d7067;
const DIM: u32 = 0xb3cabb;
const RAIL: u32 = 0x163c34;

pub struct Shell {
    focus: FocusHandle,
    core: Arc<Session>,
    sidebar: Sidebar,
    revision: u64,
    name: String,
    mark: Arc<Image>,
    current: String,
    draft: Option<String>,
    last_input: Instant,
    error: String,
    trace: bool,
    importing: bool,
    last_trace: String,
    bench: panes::Bench,
}

impl Shell {
    pub fn new(
        core: Arc<Session>,
        name: String,
        trace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let revision = core.revision();
        let sidebar = core.sidebar();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            focus,
            core,
            sidebar,
            revision,
            name,
            trace,
            importing: false,
            mark: Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../../../artwork/mellow.svg").to_vec(),
            )),
            current: String::new(),
            draft: None,
            last_input: Instant::now(),
            error: String::new(),
            last_trace: String::new(),
            bench: panes::Bench::default(),
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar.locked && self.last_input.elapsed() >= Duration::from_secs(300) {
            self.toggle_lock(cx);
            return;
        }
        let revision = self.core.revision();
        if self.revision != revision {
            self.revision = revision;
            self.sidebar = self.core.sidebar();
            if self.selected().is_none() {
                self.current.clear();
                self.draft = None;
            }
            self.reconcile_pages(cx);
            cx.notify();
        }
        self.poll_engines(cx);
    }

    fn selected(&self) -> Option<&Row> {
        self.sidebar.rows.iter().find(|row| row.id == self.current)
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        if self.importing || self.sidebar.locked || self.sidebar.paired {
            return;
        }
        if !self.bench.is_empty() {
            self.error = "End the engine check before importing a profile.".into();
            cx.notify();
            return;
        }
        self.importing = true;
        self.error.clear();
        cx.notify();
        let trial = self.core.has_trial();
        let selection = (!trial).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Import test profile".into()),
            })
        });
        let core = self.core.clone();
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = async move {
                let Some(selection) = selection else {
                    return worker.spawn(async move { Ok(Some(core.join_trial()?)) }).await;
                };
                let paths = selection.await??;
                let Some(path) = paths.and_then(|mut items| items.pop()) else {
                    return Ok::<_, anyhow::Error>(None);
                };
                worker.spawn(async move { core.import_file(&path).map(Some) }).await
            }.await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                match result {
                    Ok(Some(core)) => {
                        if this.sidebar.locked && core.lock().is_err() {
                            this.error = "Restart the lab to open the imported profile.".into();
                            cx.notify();
                            return;
                        }
                        this.bench.close(cx);
                        this.current.clear();
                        this.draft = None;
                        this.last_trace.clear();
                        let old = std::mem::replace(&mut this.core, core);
                        cx.background_executor().spawn(async move { drop(old) }).detach();
                        this.revision = this.core.revision();
                        this.sidebar = this.core.sidebar();
                    }
                    Ok(None) => {}
                    Err(_) if trial => this.error = "Could not join the test. Check that Tailscale is connected and try again.".into(),
                    Err(_) => this.error = "Could not import this test profile. Check the file or start the lab with --profile.".into(),
                }
                cx.notify();
            });
        }).detach();
    }

    fn toggle_lock(&mut self, cx: &mut Context<Self>) {
        self.last_input = Instant::now();
        self.draft = None;
        self.current.clear();
        self.error.clear();
        self.bench.close(cx);
        let result = if self.sidebar.locked {
            self.core.unlock()
        } else {
            self.core.lock()
        };
        if let Err(e) = result {
            self.error = e.to_string();
        }
        self.tick(cx);
        cx.notify();
    }

    fn edit(&mut self, action: Edit, cx: &mut Context<Self>) {
        self.error.clear();
        self.last_input = Instant::now();
        if matches!(action, Edit::Rename) && self.draft.is_none() {
            self.draft = self.selected().map(|r| r.title.clone());
            cx.notify();
            return;
        }
        let value = self.draft.take().unwrap_or_default();
        let selected = self.current.clone();
        self.write_edit(action, selected, value, cx);
    }

    fn write_edit(
        &mut self,
        action: Edit,
        selected: String,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let source = Arc::downgrade(&self.core);
        let core = Arc::clone(&self.core);
        let write = cx
            .background_executor()
            .spawn(async move { core.perform(action, selected, value) });
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar.locked || !source.ptr_eq(&Arc::downgrade(&this.core)) {
                    return;
                }
                match result {
                    Ok(id) if matches!(action, Edit::NewTab | Edit::NewFolder) => this.current = id,
                    Ok(_) => {}
                    Err(error) => this.error = error.to_string(),
                }
                this.tick(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.last_input = Instant::now();
        let key = &event.keystroke;
        let command = key.modifiers.platform || key.modifiers.control;
        if command && key.key == "q" {
            window.remove_window();
            return;
        }
        if self.sidebar.locked {
            return;
        }
        if self.core.has_trial() {
            if key.key == "enter" {
                self.import(cx);
            }
            return;
        }
        if self.bench.key(key, true) {
            return;
        }
        if let Some(draft) = self.draft.as_mut() {
            match key.key.as_str() {
                "enter" => self.edit(Edit::Rename, cx),
                "escape" => self.draft = None,
                "backspace" => {
                    draft.pop();
                }
                "space" => draft.push(' '),
                _ => {
                    if let Some(chars) = &key.key_char
                        && !command
                        && draft.len() < 1024
                    {
                        draft.push_str(chars);
                    }
                }
            }
            cx.notify();
            return;
        }
        let action = match key.key.as_str() {
            "t" if command => Edit::NewTab,
            "w" if command => Edit::Close,
            "f2" => Edit::Rename,
            "up" if key.modifiers.alt => Edit::MoveUp,
            "down" if key.modifiers.alt => Edit::MoveDown,
            _ => return,
        };
        #[cfg(target_os = "linux")]
        if self.trace && matches!(action, Edit::NewTab | Edit::Close) {
            // The private compositor harness uses the same CLOCK_MONOTONIC
            // epoch. Do not include process launch or keyboard setup in this time.
            let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            println!("input_ns={}{:09}", now.tv_sec, now.tv_nsec);
        }
        self.edit(action, cx);
    }

    fn control(
        &self,
        label: impl Into<SharedString>,
        action: Edit,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = label.into();
        chip(label).on_click(cx.listener(move |this, _, _, cx| this.edit(action, cx)))
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("items")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_1()
            .overflow_y_scroll();
        for row in &self.sidebar.rows {
            let id = row.id.clone();
            let active = self.current == id;
            let icon = if row.folder {
                "▾"
            } else if row.split {
                "◫"
            } else {
                "○"
            };
            let detail = if row.recovered {
                "Recovered"
            } else if row.folder {
                "Folder"
            } else if row.requested != "Inherit" {
                &row.requested
            } else {
                ""
            };
            list = list.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .py_2()
                    .pr_2()
                    .pl(px(12. + (row.depth.min(5) * 12) as f32))
                    .text_color(rgb(if active { INK } else { PAPER }))
                    .bg(rgb(if active { MINT } else { RAIL }))
                    .when(!active, |d| d.hover(|style| style.bg(rgb(0x285248))))
                    .child(div().text_size(px(19.)).child(icon))
                    .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(if active { GREEN } else { DIM }))
                            .child(detail.to_owned()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.bench.hide();
                        this.current = id.clone();
                        this.draft = None;
                        this.error.clear();
                        cx.notify();
                    })),
            );
        }
        let online = self.sidebar.status != "Offline";
        let status = self.sidebar.status.clone();
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_4()
            .w(px(288.))
            .h_full()
            .bg(rgb(RAIL))
            .text_color(rgb(PAPER))
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(img(self.mark.clone()).size(px(39.)).rounded_md())
                    .child(
                        div()
                            .text_size(px(23.))
                            .font_weight(FontWeight::BOLD)
                            .child("Mellow"),
                    )
                    .child(div().text_size(px(12.)).text_color(rgb(DIM)).child("NEXT")),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        chip("+   New tab")
                            .flex_1()
                            .bg(rgb(MINT))
                            .on_click(cx.listener(|this, _, _, cx| this.edit(Edit::NewTab, cx))),
                    )
                    .child(
                        chip("Folder")
                            .on_click(cx.listener(|this, _, _, cx| this.edit(Edit::NewFolder, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_color(rgb(DIM))
                    .text_size(px(12.))
                    .child("TEST SPACE")
                    .child(self.sidebar.rows.len().to_string()),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(0x3c6156))
                    .pt_3()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().size(px(8.)).rounded_full().bg(rgb(
                                if self.sidebar.connected {
                                    MINT
                                } else {
                                    0xf6be71
                                },
                            )))
                            .child(status)
                            .when(self.sidebar.pending > 0, |d| {
                                d.child(format!("· {} pending", self.sidebar.pending))
                            }),
                    )
                    .when(!self.sidebar.paired, |d| {
                        d.child(
                            chip(if self.importing {
                                "Importing…"
                            } else {
                                "Import test profile"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                        )
                    })
                    .when(self.sidebar.paired, |d| {
                        d.child(
                            chip(if online { "Go offline" } else { "Reconnect" }).on_click(
                                cx.listener(move |this, _, _, _| this.core.set_online(!online)),
                            ),
                        )
                    }),
            )
    }
}

fn chip(label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(label.clone())
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .h(px(36.))
        .px_3()
        .rounded_md()
        .bg(rgb(0xe4ebe2))
        .text_color(rgb(INK))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.))
        .hover(|style| style.bg(rgb(0xccdfcc)))
        .child(label)
}
impl Shell {
    fn editor(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .child(self.inspector(cx))
    }

    fn inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .max_w(px(720.))
            .w_full();
        if let Some(row) = self.selected() {
            panel = panel.child(kicker(if row.folder {
                "FOLDER"
            } else if row.split {
                "SPLIT TAB"
            } else {
                "TAB"
            }));
            if let Some(title) = &self.draft {
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .bg(rgb(0xffffff))
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(GREEN))
                                .p_2()
                                .flex_1()
                                .child(format!("{title}│")),
                        )
                        .child(self.control("Save", Edit::Rename, cx))
                        .child(chip("Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.draft = None;
                            cx.notify();
                        }))),
                );
            } else {
                panel = panel
                    .child(
                        div()
                            .text_size(px(32.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .flex_wrap()
                            .child(self.control("Rename", Edit::Rename, cx))
                            .child(self.control("Move up", Edit::MoveUp, cx))
                            .child(self.control("Move down", Edit::MoveDown, cx))
                            .child(self.control("Into folder above", Edit::Nest, cx))
                            .child(self.control("Out of folder", Edit::Outdent, cx))
                            .child(self.control(
                                if row.folder {
                                    "Remove folder"
                                } else {
                                    "Close tab"
                                },
                                Edit::Close,
                                cx,
                            )),
                    );
                if !row.folder {
                    let edits = div().flex().gap_2().flex_wrap();
                    let edits = edits.child(self.test_button(row.split, cx));
                    panel = panel.child(
                        edits
                            .child(self.control(
                                if row.split {
                                    "Remove split"
                                } else {
                                    "Split with another tab"
                                },
                                Edit::Split,
                                cx,
                            ))
                            .when(row.split, |buttons| {
                                buttons.child(self.control("Swap panes", Edit::Swap, cx))
                            })
                            .child(self.control("Test navigation", Edit::Navigate, cx))
                            .child(self.control(
                                format!("Tab engine · {}", row.tab_engine),
                                Edit::TabEngine,
                                cx,
                            )),
                    );
                }
            }
        } else {
            let heading = if self.sidebar.rows.is_empty() {
                "Open a test tab"
            } else {
                "Select a tab or folder"
            };
            let hint = if self.sidebar.paired {
                "Each edit has a short ID. Look for the same ID on the other screens. Changes from another device leave your selection alone."
            } else {
                "Import a test profile to sync with other devices. Your local edits stay in this profile."
            };
            panel = panel
                .child(kicker("LIVE SIDEBAR TEST"))
                .child(
                    div()
                        .text_size(px(34.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(heading),
                )
                .child(
                    div()
                        .line_height(px(24.))
                        .text_color(rgb(QUIET))
                        .child(hint),
                );
        }
        panel.child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .mt_4()
                .border_t_1()
                .border_color(rgb(0xdce3da))
                .pt_4()
                .child(kicker("ENGINE PREFERENCES"))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(self.control(
                            format!(
                                "Global · {}",
                                if self.sidebar.global_engine == "Inherit" {
                                    "Platform default"
                                } else {
                                    &self.sidebar.global_engine
                                }
                            ),
                            Edit::GlobalEngine,
                            cx,
                        ))
                        .child(self.control(
                            format!("Space · {}", self.sidebar.space_engine),
                            Edit::SpaceEngine,
                            cx,
                        )),
                ),
        )
    }
}

fn kicker(label: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(QUIET))
        .child(label)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .size_full()
            .flex()
            .bg(rgb(PAPER))
            .text_color(rgb(INK))
            .text_size(px(15.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.last_input = Instant::now()),
            );
        let root = root.on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
            this.bench.key(&event.keystroke, false);
        }));
        if self.sidebar.locked {
            return root
                .flex_col()
                .justify_center()
                .items_center()
                .gap_4()
                .child(img(self.mark.clone()).size(px(64.)).rounded_lg())
                .child(div().text_size(px(26.)).child("Test Space locked"))
                .child(
                    chip("Unlock test Space")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_lock(cx))),
                )
                .child(self.error.clone());
        }
        if self.core.has_trial() {
            return root
                .flex_col()
                .justify_center()
                .items_center()
                .gap_4()
                .child(img(self.mark.clone()).size(px(64.)).rounded_lg())
                .child(kicker("MELLOW NEXT"))
                .child(
                    div()
                        .text_size(px(32.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Windows PC and Android phone"),
                )
                .child(
                    div()
                        .text_color(rgb(QUIET))
                        .child("Join the same test Space on both devices over Tailscale."),
                )
                .child(
                    chip(if self.importing {
                        "Joining…"
                    } else {
                        "Join test"
                    })
                    .px_6()
                    .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(rgb(QUIET))
                        .child("Use test tabs only. Your existing browser stays separate."),
                )
                .child(div().text_color(rgb(0x9a3e1a)).child(self.error.clone()));
        }
        let trace = self.sidebar.trace.clone();
        if self.trace && !trace.is_empty() && trace != self.last_trace {
            self.last_trace = trace.clone();
            let sequence = self.sidebar.sequence;
            let marker = trace.clone();
            window
                .on_next_frame(move |_, _| println!("frame_callback seq={sequence} edit={marker}"));
        }
        let toolbar = div()
            .flex()
            .w_full()
            .items_center()
            .gap_3()
            .p_4()
            .border_b_1()
            .border_color(rgb(0xdce3da))
            .child(kicker("LAST EDIT"))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(22.))
                    .child(if trace.is_empty() {
                        "—".to_owned()
                    } else {
                        trace
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.))
                    .text_color(rgb(QUIET))
                    .child(format!("Sequence {}", self.sidebar.sequence)),
            )
            .when(self.sidebar.conflicts > 0, |d| {
                d.child(format!("{} conflicts", self.sidebar.conflicts))
            });
        let toolbar = toolbar.child(self.compare_button(cx));
        let toolbar = toolbar
            .child(chip("Lock").on_click(cx.listener(|this, _, _, cx| this.toggle_lock(cx))));
        root.child(self.rail(cx)).child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(toolbar)
                .child(self.work_area(cx))
                .when(!self.error.is_empty(), |d| {
                    d.child(
                        div()
                            .m_4()
                            .p_3()
                            .rounded_md()
                            .bg(rgb(0xffe6c6))
                            .child(self.error.clone()),
                    )
                }),
        )
    }
}
