mod slot;
use super::*;
use mellow_host::{Engine, Input};
use slot::{Choice, Slot, name};

#[derive(Default)]
pub(super) struct Bench {
    slots: Vec<Slot>,
    focus: Option<usize>,
    visible: bool,
}

impl Bench {
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
    pub fn close(&mut self, cx: &mut App) {
        for mut slot in self.slots.drain(..) {
            slot.stop(cx)
        }
        self.visible = false;
        self.focus = None;
    }
    pub fn hide(&mut self) {
        for slot in &mut self.slots {
            slot.set_hidden(true);
        }
        self.visible = false;
        self.focus = None;
    }

    fn send_pointer(&mut self, index: usize, position: Point<Pixels>, press: Option<bool>) {
        let Some(slot) = self.slots.get_mut(index) else {
            return;
        };
        let local = position - slot.bounds.get().origin;
        slot.input(Input::Motion(
            f32::from(local.x) as f64,
            f32::from(local.y) as f64,
        ));
        if let Some(down) = press {
            if down {
                self.focus = Some(index);
            }
            slot.pressed = down;
            slot.input(Input::Button(0x110, down));
        }
    }

    pub fn key(&mut self, key: &Keystroke, down: bool) -> bool {
        let Some(slot) = self.focus.and_then(|i| self.slots.get_mut(i)) else {
            return false;
        };
        if key.modifiers.platform || key.modifiers.control || key.modifiers.alt {
            return false;
        }
        let Some(code) = evdev(&key.key) else {
            return false;
        };
        if slot.shifted != key.modifiers.shift {
            slot.shifted = key.modifiers.shift;
            slot.input(Input::Key(42, slot.shifted));
        }
        slot.input(Input::Key(code, down));
        if !down && slot.shifted {
            slot.shifted = false;
            slot.input(Input::Key(42, false));
        }
        true
    }
}

// Basic US layout for the controlled text field. IME and xkb keymap sharing
// need a separate native path.
fn evdev(key: &str) -> Option<u32> {
    for (row, start) in [
        ("1234567890-=", 2),
        ("qwertyuiop[]", 16),
        ("asdfghjkl;'", 30),
        ("zxcvbnm,./", 44),
    ] {
        if key.len() == 1
            && let Some(n) = row.find(key)
        {
            return Some(start + n as u32);
        }
    }
    Some(match key {
        "backspace" => 14,
        "tab" => 15,
        "enter" => 28,
        "space" => 57,
        "left" => 105,
        "right" => 106,
        "up" => 103,
        "down" => 108,
        "delete" => 111,
        "escape" => 1,
        "home" => 102,
        "end" => 107,
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum Tool {
    Switch,
    Freeze,
    Stop,
    Restart,
    Isolation,
    Blocker,
    Swap,
    Reopen,
    Discard,
}

impl Shell {
    pub(super) fn reconcile_pages(&mut self, cx: &mut Context<Self>) {
        if self.sidebar.locked {
            self.bench.close(cx);
            return;
        }
        let count = self.bench.slots.len();
        self.bench
            .slots
            .retain_mut(|slot| slot.reconcile(&self.sidebar.rows, &self.core, cx));
        if self.bench.slots.len() != count {
            self.bench.focus = None;
            cx.notify();
        }
        if self.bench.slots.is_empty() {
            self.bench.hide();
            return;
        }
        // A shared swap keeps both the host and the focus with the tab.
        if let [a, b] = self.bench.slots.as_slice()
            && let (Some(a), Some(b)) = (&a.tab, &b.tab)
            && let Some(left) = self.sidebar.rows.iter().find(|r| &r.id == a)
            && let Some(right) = self.sidebar.rows.iter().find(|r| &r.id == b)
            && left.split
            && left.grid_id == right.grid_id
            && left.pane_index > right.pane_index
        {
            self.bench.slots.swap(0, 1);
            self.bench.focus = self.bench.focus.map(|i| 1 - i);
        }
    }

    pub(super) fn poll_engines(&mut self, cx: &mut Context<Self>) {
        if !self.bench.visible {
            return;
        }
        let mut changed = false;
        let mut saves = Vec::new();
        for slot in &mut self.bench.slots {
            let (dirty, persist) = slot.poll(&self.core, cx);
            changed |= dirty;
            if let (Some(engine), Some(tab)) = (persist, &slot.tab) {
                saves.push((tab.clone(), name(engine).to_owned()));
            }
        }
        for (tab, engine) in saves {
            self.write_edit(Edit::TabEngine, tab, engine, cx)
        }
        if changed {
            cx.notify()
        }
    }

    fn launch(&mut self, mut slots: Vec<Slot>, cx: &mut Context<Self>) {
        if self.bench.slots.iter().any(|slot| slot.recovery) {
            self.error = "Reopen or discard the local copy before starting a new check.".into();
            if !self.bench.visible {
                self.toggle_comparison(cx);
            }
            return;
        }
        self.bench.close(cx);
        self.error.clear();
        self.draft = None;
        for slot in &mut slots {
            slot.start(&self.core, slot.choice, false, cx);
        }
        self.bench.slots = slots;
        self.bench.visible = true;
        cx.notify();
    }

    fn selected_pages(&mut self, cx: &mut Context<Self>) {
        let Ok(ids) = self.core.pane_ids(self.current.clone()) else {
            return;
        };
        let mut slots = vec![];
        for id in ids.into_iter().take(2) {
            let Some(row) = self.sidebar.rows.iter().find(|row| row.id == id) else {
                return;
            };
            let Some(choice) = Choice::for_tab(row) else {
                self.error =
                    "No engine helper found. Configure an engine helper and restart the lab."
                        .into();
                cx.notify();
                return;
            };
            slots.push(Slot::new(Some(row), choice));
        }
        self.launch(slots, cx);
    }

    fn toggle_comparison(&mut self, cx: &mut Context<Self>) {
        if self.bench.visible {
            if self.bench.slots.iter().any(|s| s.recovery) {
                self.error = "Reopen or discard the local copy before ending the check.".into();
            } else {
                self.bench.close(cx);
            }
        } else if !self.bench.slots.is_empty() {
            for slot in &mut self.bench.slots {
                slot.set_hidden(false);
            }
            self.bench.visible = true;
        } else {
            let chromium = Choice::new(Engine::Chromium, false);
            let gecko = Choice::new(Engine::Gecko, false);
            let mut available = vec![];
            if chromium.binary().is_some() {
                available.push(Slot::new(None, chromium));
            }
            if gecko.binary().is_some() {
                available.push(Slot::new(None, gecko));
            } else if chromium.offscreen() && !available.is_empty() {
                available.push(Slot::new(
                    None,
                    Choice {
                        filtering: false,
                        ..chromium
                    },
                ));
            }
            if available.is_empty() {
                self.error = if cfg!(target_os = "linux") {
                    "Run scripts/desktop-lab.sh to load the test engines.".into()
                } else {
                    "Set MELLOW_CEF_OSR to the bundled Chromium helper and restart the lab.".into()
                };
            } else {
                self.launch(available, cx);
            }
        }
        cx.notify();
    }

    fn reopen(&mut self, index: usize, cx: &mut Context<Self>) {
        let slot = &mut self.bench.slots[index];
        let Some(generation) = slot.generation().map(str::to_owned) else {
            return;
        };
        if !slot.recovery || slot.reopening {
            return;
        }
        slot.reopening = true;
        self.error.clear();
        let core = self.core.clone();
        let title = slot.title.clone();
        let write = cx
            .background_executor()
            .spawn(async move { core.perform(Edit::NewTab, String::new(), title) });
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| {
                this.tick(cx);
                let Some(slot) = this
                    .bench
                    .slots
                    .iter_mut()
                    .find(|s| s.recovery && s.generation() == Some(&generation))
                else {
                    return;
                };
                slot.reopening = false;
                match result {
                    Ok(id) => {
                        if let Some(row) = this.sidebar.rows.iter().find(|r| r.id == id) {
                            slot.bind(row);
                            this.current = id;
                        }
                    }
                    Err(error) => this.error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn tool(&mut self, index: usize, action: Tool, cx: &mut Context<Self>) {
        let Some(slot) = self.bench.slots.get_mut(index) else {
            return;
        };
        let choice = slot.choice;
        match action {
            Tool::Reopen => self.reopen(index, cx),
            Tool::Discard => {
                self.bench.slots.remove(index).stop(cx);
                self.bench.focus = None;
                if self.bench.slots.is_empty() {
                    self.bench.hide();
                }
                self.error.clear();
            }
            Tool::Switch => slot.start(&self.core, choice.other(), slot.tab.is_some(), cx),
            Tool::Freeze => slot.toggle_freeze(),
            Tool::Swap => {
                if let Some(tab) = slot.tab.clone() {
                    self.write_edit(Edit::Swap, tab, String::new(), cx)
                }
            }
            Tool::Stop => slot.stop(cx),
            Tool::Restart => slot.start(&self.core, choice, false, cx),
            Tool::Isolation => slot.start(
                &self.core,
                Choice::new(choice.engine, !choice.isolated),
                false,
                cx,
            ),
            Tool::Blocker => slot.start(
                &self.core,
                if choice.offscreen() {
                    Choice {
                        filtering: !choice.filtering,
                        ..choice
                    }
                } else {
                    Choice {
                        ubo: !choice.ubo,
                        ..choice
                    }
                },
                false,
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn compare_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if self.bench.visible {
            "End check"
        } else if self.bench.slots.iter().any(|s| s.recovery) {
            "View local copy"
        } else if self.bench.slots.is_empty() {
            "Compare engines"
        } else {
            "Resume check"
        };
        chip(label).on_click(cx.listener(|this, _, _, cx| this.toggle_comparison(cx)))
    }

    pub(super) fn test_button(&self, split: bool, cx: &mut Context<Self>) -> impl IntoElement {
        chip(if split {
            "Load split"
        } else {
            "Load test page"
        })
        .on_click(cx.listener(|this, _, _, cx| this.selected_pages(cx)))
    }

    fn page_view(&self, i: usize, slot: &Slot, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = slot.bounds.clone();
        let mut surface = div()
            .id(("surface", i))
            .relative()
            .overflow_hidden()
            .flex_1()
            .min_h_0()
            .bg(rgb(0xfffcf6))
            .flex()
            .items_center()
            .justify_center()
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, _| {
                this.bench.send_pointer(i, event.position, None);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.last_input = Instant::now();
                    this.bench.send_pointer(i, event.position, Some(true));
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseUpEvent, _, _| {
                    this.bench.send_pointer(i, event.position, Some(false));
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseUpEvent, _, _| {
                    if this.bench.slots.get(i).is_some_and(|s| s.pressed) {
                        this.bench.send_pointer(i, event.position, Some(false));
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, _| {
                this.last_input = Instant::now();
                this.bench.send_pointer(i, event.position, None);
                let delta = event.delta.pixel_delta(px(28.));
                if let Some(slot) = this.bench.slots.get_mut(i) {
                    slot.input(Input::Scroll(
                        -f32::from(delta.x) as f64,
                        -f32::from(delta.y) as f64,
                    ));
                }
            }));
        if let Some(image) = &slot.image {
            surface = surface.child(
                img(image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            );
        } else {
            surface = surface.child(if slot.starting() || slot.available() {
                "Loading the test page…"
            } else {
                "Engine stopped"
            });
        }
        surface
    }
    fn tool_button(
        index: usize,
        label: &'static str,
        action: Tool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id((label, index))
            .px_2()
            .py_1()
            .rounded_md()
            .text_size(px(12.))
            .bg(rgb(0xe4ebe2))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0xc5ddc9)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.tool(index, action, cx)))
    }
    fn comparison(&self, cx: &mut Context<Self>) -> Div {
        let mut group = div().flex().flex_1().min_h_0().gap_3().p_3();
        for (i, slot) in self.bench.slots.iter().enumerate() {
            let active = self.bench.focus == Some(i);
            let choice = slot.choice;
            let version = if slot.version == 0 {
                String::new()
            } else {
                format!(" {}", slot.version)
            };
            let row = slot
                .tab
                .as_ref()
                .and_then(|id| self.sidebar.rows.iter().find(|r| &r.id == id));
            let label = if slot.frozen() {
                "Frozen"
            } else if slot.starting() {
                "Starting…"
            } else if choice.isolated {
                "Isolated"
            } else if choice.filtering {
                "Built-in filter"
            } else if choice.ubo {
                "uBlock Origin"
            } else {
                "No blocker"
            };
            let label = div().text_size(px(12.)).text_color(rgb(QUIET)).child(label);
            let mut tools = div().flex().flex_wrap().gap_1().p_2();
            if slot.available() && !slot.recovery {
                tools = tools
                    .when(choice.other().binary().is_some(), |buttons| {
                        buttons.child(Self::tool_button(i, "Switch engine", Tool::Switch, cx))
                    })
                    .child(Self::tool_button(
                        i,
                        if slot.frozen() { "Resume" } else { "Freeze" },
                        Tool::Freeze,
                        cx,
                    ))
                    .child(Self::tool_button(
                        i,
                        if choice.isolated {
                            "Ordinary"
                        } else {
                            "Isolate"
                        },
                        Tool::Isolation,
                        cx,
                    ));
                if choice.offscreen() {
                    tools = tools.child(Self::tool_button(
                        i,
                        if choice.filtering {
                            "Filter off"
                        } else {
                            "Filter on"
                        },
                        Tool::Blocker,
                        cx,
                    ));
                }
                if !choice.isolated && choice.engine == Engine::Gecko {
                    tools = tools.child(Self::tool_button(
                        i,
                        if choice.ubo {
                            "Disable uBO"
                        } else {
                            "Enable uBO"
                        },
                        Tool::Blocker,
                        cx,
                    ));
                }
            }
            if i == 0 && row.is_some_and(|r| r.split) && self.bench.slots.len() == 2 {
                tools = tools.child(Self::tool_button(i, "Swap panes", Tool::Swap, cx));
            }
            if slot.recovery {
                if slot.reopening {
                    tools = tools.child("Reopening…");
                } else {
                    if slot.available() {
                        tools = tools.child(Self::tool_button(
                            i,
                            "Reopen as new tab",
                            Tool::Reopen,
                            cx,
                        ));
                    }
                    if slot.frozen() {
                        tools = tools.child(Self::tool_button(i, "Resume", Tool::Freeze, cx));
                    }
                    tools = tools.child(Self::tool_button(
                        i,
                        "Discard local copy",
                        Tool::Discard,
                        cx,
                    ));
                }
            } else if slot.available() || slot.starting() {
                tools = tools.child(Self::tool_button(i, "Stop", Tool::Stop, cx));
            } else {
                tools = tools.child(Self::tool_button(i, "Restart", Tool::Restart, cx));
            }
            let pane = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .h_full()
                .border_1()
                .border_color(rgb(if active { GREEN } else { 0xd5dfd5 }))
                .rounded_lg()
                .overflow_hidden()
                .bg(rgb(0xffffff))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .items_center()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{}{version}", name(choice.engine))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.))
                                .child(if slot.recovery {
                                    "Local copy".into()
                                } else {
                                    slot.title.clone()
                                }),
                        )
                        .child(label),
                )
                .when_some(row, |d, row| {
                    if row.requested != "Inherit" && row.requested != name(choice.engine) {
                        d.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_size(px(13.))
                                .bg(rgb(0xffe6c6))
                                .child(format!(
                                    "{} requested · {} running",
                                    row.requested,
                                    name(choice.engine)
                                )),
                        )
                    } else {
                        d
                    }
                })
                .child(self.page_view(i, slot, cx))
                .when(!slot.message.is_empty(), |d| {
                    d.child(
                        div()
                            .p_2()
                            .text_size(px(13.))
                            .bg(rgb(0xffe6c6))
                            .child(slot.message.clone()),
                    )
                })
                .child(tools);
            group = group.child(pane);
        }
        group
    }
    pub(super) fn work_area(&self, cx: &mut Context<Self>) -> Div {
        if self.bench.visible {
            self.comparison(cx)
        } else {
            self.editor(cx)
        }
    }
}
