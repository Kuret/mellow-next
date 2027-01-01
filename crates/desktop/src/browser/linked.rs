//! An opt-in local testing surface. The normal window, tab selection and
//! saved split remain intact until the comparison is closed. Its panes use
//! the site data of this Space, like the tabs next to them.
use super::*;
mod inspect;
use mellow_desktop::page::comparison::{Comparison, PageSize, Pane, Standing};
pub(super) use mellow_desktop::page::comparison::{HistoryStep, ReturnStep};
use mellow_host::compare::{Mode, Reason};

#[derive(Clone, Copy, Debug)]
pub(super) enum Control {
    /// Every pane on its own.
    Separate,
    Follow,
    /// Asks the first time in a comparison.
    Mirror,
    ConfirmMirror,
    Modes,
    Lead {
        pane: usize,
        was_linked: bool,
    },
    Select(usize),
    History(bool),
    Reload(bool),
    Leave(HistoryStep),
    Return,
    ConfirmReturn(ReturnStep),
    Retry(usize),
    Sample,
    Reset(bool),
    End(bool),
    Scale(i16),
    Viewport(i8),
    Inspect,
    Originals,
    Tolerance,
    Reference(usize),
    Live,
}

fn engine_version(pane: &Pane) -> &str {
    if pane.failed {
        "Stopped"
    } else if pane.stalled() {
        "No response"
    } else if pane.version.is_empty() {
        "Starting…"
    } else {
        &pane.version
    }
}

fn names(scene: &Comparison, state: impl Fn(Standing) -> bool) -> String {
    let found = scene
        .panes
        .iter()
        .enumerate()
        .filter(|&(i, _)| state(scene.standing(i)))
        .map(|(_, pane)| pane.engine)
        .collect::<Vec<_>>();
    match found.split_last() {
        Some((last, [])) => (*last).into(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn standing_label(state: Standing) -> &'static str {
    match state {
        Standing::Leading => "Leading",
        Standing::Following => "",
        Standing::Waiting => "Catching up",
        Standing::Elsewhere => "Different page",
        Standing::Held => "Not opened",
        Standing::Missed => "No match",
        Standing::LeftOut(reason) => match reason {
            Reason::Page => "Left out: other page",
            Reason::Focus => "Left out: missed a key",
            Reason::Sensitive => "Left out: private field",
            Reason::Timeout => "Left out: no answer",
            Reason::Drag => "Left out: missed a drag",
            _ => "Left out: no match",
        },
        Standing::Stopped => "Stopped",
    }
}

/// Why this pane is left out, after its name.
fn left_out(reason: Reason) -> &'static str {
    match reason {
        Reason::Page => "was on another page",
        Reason::Focus => "can’t repeat that key",
        Reason::Sensitive => "doesn’t have what you typed in a private field",
        Reason::Timeout => "didn’t answer in time",
        Reason::Drag => "can’t tell where you dragged something",
        _ => "doesn’t show the same thing around that control",
    }
}

/// The name of each way to use the panes, in the sidebar and in the menu.
pub(super) const SEPARATE: &str = "Use separately";
pub(super) const FOLLOW: &str = "Follow";
pub(super) const MIRROR: &str = "Mirror clicks and typing";

fn standing_color(p: &Theme, linked: bool, state: Standing) -> gpui::Rgba {
    match state {
        Standing::Stopped => p.danger,
        Standing::Missed | Standing::LeftOut(_) | Standing::Elsewhere | Standing::Held
            if linked =>
        {
            rgb(0xffa242)
        }
        Standing::Waiting => p.sub,
        _ => p.accent,
    }
}

fn status(scene: &Comparison) -> String {
    let leader = scene.panes[scene.leader()].engine;
    if let Some(stop) = scene.stopped() {
        let engine = scene.panes[stop.pane].engine;
        return match stop.reason {
            Reason::Sensitive => "This could sign you in, pay or confirm something, so no pane got it. Choose Use separately and do it in each pane.".into(),
            Reason::Interrupted if scene.panes[stop.pane].failed => {
                format!("{engine} stopped. Choose Retry to open the page again.")
            }
            Reason::Paused => "Each pane works independently.".into(),
            _ => format!("Input stopped in {engine}."),
        };
    }
    // "Gecko is" or "Gecko and Ladybird are".
    let agree = |names: &str, one: &'static str, more: &'static str| {
        if names.contains(" and ") { more } else { one }
    };
    let missed = names(scene, |s| s == Standing::Missed);
    let out = names(scene, |s| matches!(s, Standing::LeftOut(_)));
    let reason = (0..scene.panes.len()).find_map(|i| match scene.standing(i) {
        Standing::LeftOut(reason) => Some(reason),
        _ => None,
    });
    let held = names(scene, |s| s == Standing::Held);
    let elsewhere = names(scene, |s| s == Standing::Elsewhere);
    let waiting = names(scene, |s| s == Standing::Waiting);
    if scene.choosing_field() {
        format!("Click an empty text field in the {leader} pane. Esc cancels.")
    } else if !scene.interactive(scene.leader()) {
        format!("Waiting for {leader} to load…")
    } else if scene.kept_private() {
        format!("This field is private. What you type stays in the {leader} pane.")
    } else if let Some(pane) = scene.refused() {
        format!(
            "{} asked for a file, a permission, a dialog or a new window. A comparison doesn’t offer those.",
            scene.panes[pane].engine
        )
    } else if let Some(reason) = reason {
        let engine = scene
            .panes
            .iter()
            .enumerate()
            .find(|(i, _)| matches!(scene.standing(*i), Standing::LeftOut(_)))
            .map_or("", |(_, pane)| pane.engine);
        let who = agree(&out, "It", engine);
        let gets = agree(&out, "It gets", "They get");
        format!(
            "{out} {}. {who} {}. {gets} no clicks or keys until every pane opens a new page, or until you choose Link again.",
            agree(&out, "is left out", "are left out"),
            left_out(reason)
        )
    } else if !missed.is_empty() {
        format!("No match in {missed} for this cookie choice. Make it there yourself.")
    } else if !held.is_empty() {
        let follow = agree(&held, "It follows", "They follow");
        format!(
            "{held} didn’t open this address, because it may work only once or do something by itself. {follow} from the next page on."
        )
    } else if !elsewhere.is_empty() {
        let show = agree(&elsewhere, "shows", "show");
        let follow = agree(&elsewhere, "It follows", "They follow");
        format!("{elsewhere} {show} a different page. {follow} from the next page on.")
    } else if !waiting.is_empty() {
        let are = agree(&waiting, "is", "are");
        format!("{waiting} {are} catching up.")
    } else {
        match scene.mode() {
            Mode::Follow => format!(
                "The others follow {leader}: scrolling, addresses and your cookie choices. Clicks and typing stay in {leader}."
            ),
            Mode::Mirror => {
                format!("What you click and type in {leader} is repeated in every pane.")
            }
        }
    }
}

impl Browser {
    pub(super) fn start_comparison(
        &mut self,
        id: String,
        revision: String,
        engines: Adapters,
        pane: usize,
        w: &Window,
        cx: &mut Cx,
    ) {
        let Some((row, _)) = self.comparison_source(&id).filter(|(row, _)| {
            self.comparison_adapters(&row.url)
                .comparisons()
                .contains(&engines)
                && pane < engines.available().count()
                && row.navigation_id == revision
                && self
                    .pages
                    .get(&id)
                    .is_some_and(|p| !p.loading && p.failure.is_none())
        }) else {
            self.tell("Wait for the page to finish loading, then try again.");
            return;
        };
        let address = row.url.clone();
        if !self.prepare_storage(None) {
            return;
        }
        let area = layout::canvas(
            w.viewport_size(),
            self.prefs.sidebar_width,
            self.prefs.right_side,
            true,
            self.full,
        );
        self.send_rules();
        let space = self.space_key();
        let profile = self
            .storage
            .for_comparison(self.core.is_protected())
            .map(|storage| Profile::new(storage, space));
        let Some(scene) = Comparison::new(address, engines, pane, area, w.scale_factor(), profile)
        else {
            self.tell("This engine is unavailable on this device.");
            return;
        };
        self.dismiss();
        self.selection.clear();
        self.mouse_page = None;
        self.resize = None;
        self.peek = false;
        self.edge = None;
        self.outlet = None;
        self.message = None;
        for page in self.pages.values_mut() {
            page.hide();
        }
        self.linked = Some(Box::new(scene));
        cx.notify();
    }

    pub(super) fn pause_comparison(&mut self) {
        if let Some(session) = &mut self.linked {
            session.pause(session.leader(), Reason::Paused);
        }
    }

    pub(super) fn end_comparison(&mut self, cx: &mut App) {
        if let Some(mut scene) = self.linked.take() {
            scene.close(cx);
            self.menu = None;
            // A zoomed pane also changed the level that Chromium keeps for
            // this site. Give every tab its own back.
            for page in self.pages.values_mut() {
                let zoom = page.zoom;
                page.action(Web::Zoom(zoom));
            }
        }
    }

    pub(super) fn comparison_control(
        &mut self,
        control: Control,
        at: Pos,
        w: &Window,
        cx: &mut Cx,
    ) {
        let space = self.space_key();
        let Some(scene) = &mut self.linked else {
            return;
        };
        if scene.inspecting()
            && !matches!(
                control,
                Control::End(_)
                    | Control::Originals
                    | Control::Tolerance
                    | Control::Reference(_)
                    | Control::Live
            )
        {
            return;
        }
        match control {
            Control::Inspect => {
                scene.inspect(false);
            }
            Control::Originals => scene.toggle_originals(),
            Control::Reference(i) => {
                if let Some(view) = scene.inspection() {
                    scene.select_reference(i, view.exact(), cx);
                }
            }
            Control::Tolerance => {
                if let Some(view) = scene.inspection() {
                    scene.select_reference(view.reference(), !view.exact(), cx);
                }
            }
            Control::Live => scene.exit_inspection(cx),
            Control::History(forward) => {
                if let Some(step) = scene.history(forward) {
                    if step.edited {
                        self.popup(Panel::LeaveTestPage(step), at);
                    } else {
                        scene.travel(step);
                    }
                }
            }
            Control::Leave(step) => scene.travel(step),
            Control::Reload(fresh) => scene.reload(fresh),
            Control::Return => {
                if let Some(step) = scene.return_step() {
                    if scene.edited {
                        self.popup(Panel::ReturnToStart(step), at);
                    } else {
                        scene.return_to_start(step);
                    }
                }
            }
            Control::ConfirmReturn(step) => scene.return_to_start(step),
            Control::Separate => scene.separate(),
            Control::Follow => scene.choose_mode(Mode::Follow),
            Control::Mirror if !scene.agreed() => self.popup(Panel::ConfirmMirror, at),
            Control::Mirror | Control::ConfirmMirror => scene.choose_mode(Mode::Mirror),
            Control::Modes => self.popup(Panel::ComparisonModes, at),
            Control::Sample => scene.toggle_sample(),
            Control::Lead { pane, was_linked } => scene.choose_leader(pane, was_linked),
            Control::Select(i) => scene.select_pane(i),
            Control::Retry(i) => {
                let profile = self
                    .storage
                    .for_comparison(self.core.is_protected())
                    .map(|storage| Profile::new(storage, space));
                scene.retry_failed(i, profile, cx);
            }
            Control::Reset(false) | Control::End(false) if scene.edited => {
                self.popup(
                    Panel::DiscardComparison(matches!(control, Control::Reset(_))),
                    at,
                );
            }
            Control::Reset(_) => {
                let profile = self
                    .storage
                    .for_comparison(self.core.is_protected())
                    .map(|storage| Profile::new(storage, space));
                scene.restart(self.content, w.scale_factor(), profile, cx);
            }
            Control::End(_) => self.end_comparison(cx),
            Control::Scale(delta) => scene.change_zoom(delta),
            Control::Viewport(direction) => {
                if let Some(size) = scene.page_size() {
                    scene.set_page_size(size.cycle(direction));
                }
            }
        }
        cx.notify();
    }

    fn comparison_button(
        &self,
        glyph: &'static str,
        label: &'static str,
        cmd: Control,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        hbox()
            .id(label)
            .w_full()
            .h(px(34.))
            .flex_none()
            .role(Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .rounded(px(8.))
            .px(px(10.))
            .gap(px(9.))
            .hover(move |d| d.bg(p.hover))
            .child(icon(glyph, 15.).text_color(p.sub))
            .child(ellipsis(label))
            .on_click(cx.listener(move |this, _, w, cx| this.run(Op::Linked(cmd), w, cx)))
    }

    fn engine_row(&self, scene: &Comparison, pane: &Pane, i: usize, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let leading = scene.leader() == i;
        let state = scene.standing(i);
        let action = if pane.failed {
            "Retry"
        } else if scene.linked() && !standing_label(state).is_empty() {
            standing_label(state)
        } else if scene.can_lead(i) {
            "Lead"
        } else {
            ""
        };
        let color = standing_color(&p, scene.linked(), state);
        let version = engine_version(pane);
        let title = if pane.failed {
            format!("Retry {}", pane.engine)
        } else {
            format!("Lead with {}", pane.engine)
        };
        // A pause between pointer down and up must not turn a leader
        // change into a request to resume input on diverging pages.
        let control = if pane.failed {
            "comparison-retry"
        } else if scene.linked() {
            "comparison-engine"
        } else {
            "comparison-relink"
        };
        let mut row = vbox()
            .id((control, i))
            .role(Role::Button)
            .aria_label(title)
            .w_full()
            .flex_none()
            .px(px(10.))
            .py(px(8.))
            .gap(px(2.))
            .rounded(px(9.))
            .when(
                leading && scene.linked() || !scene.linked() && scene.focus == i,
                |el| el.bg(p.active),
            )
            .child(
                hbox()
                    .w_full()
                    .gap(px(6.))
                    .child(ellipsis(pane.engine).font_weight(FontWeight::MEDIUM))
                    .child(caption(action, color)),
            )
            .child(caption(version.to_owned(), p.sub).truncate());
        if !pane.url.is_empty() {
            row = row.child(caption(pane.url.clone(), p.sub).w_full().truncate());
        }
        let command = if pane.failed {
            Some(Control::Retry(i))
        } else if scene.can_lead(i) && (!scene.linked() || !leading) {
            Some(Control::Lead {
                pane: i,
                was_linked: scene.linked(),
            })
        } else {
            None
        };
        if let Some(command) = command {
            row = row
                .cursor_pointer()
                .hover(move |e| e.bg(p.hover))
                .on_click(cx.listener(move |this, _, w, cx| this.run(Op::Linked(command), w, cx)));
        }
        row
    }

    fn size_picker(&self, size: PageSize, cx: &mut Cx) -> Div {
        let p = self.theme;
        let (label, action, step) = match size.dimensions() {
            Some((w, h)) => (format!("{w} × {h}"), "Fit pages to panes", 0),
            None => ("Fit pane".into(), "Try a fixed viewport", 1),
        };
        vbox()
            .w_full()
            .flex_none()
            .gap(px(2.))
            .pt(px(6.))
            .child(caption("Viewport", p.sub).px(px(10.)))
            .child(
                hbox()
                    .justify_center()
                    .w_full()
                    .h(px(34.))
                    .gap(px(3.))
                    .child(self.tool(
                        "pair-prev-size",
                        "arrow-left",
                        "Previous viewport size",
                        Op::Linked(Control::Viewport(-1)),
                        cx,
                    ))
                    .child(
                        center()
                            .id("pair-size")
                            .min_w_0()
                            .max_w(px(100.))
                            .flex_1()
                            .h(px(30.))
                            .rounded(px(7.))
                            .bg(p.field)
                            .text_size(px(12.))
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label(format!("{label}. {action}"))
                            .tooltip(hint(action))
                            .hover(move |d| d.bg(p.hover))
                            .child(ellipsis(label).text_center())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.run(Op::Linked(Control::Viewport(step)), w, cx)
                            })),
                    )
                    .child(self.tool(
                        "pair-next-size",
                        "arrow-right",
                        "Next viewport size",
                        Op::Linked(Control::Viewport(1)),
                        cx,
                    )),
            )
    }

    fn comparison_sidebar(&self, scene: &Comparison, w: &Window, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let paused = !scene.linked();
        let short = f32::from(w.viewport_size().height) < 550.;
        let mut content = vbox().w_full().gap(px(5.)).child(
            hbox()
                .w_full()
                .px(px(9.))
                .h(px(32.))
                .gap(px(8.))
                .flex_none()
                .child(icon("columns-2", 16.).text_color(p.accent))
                .child(ellipsis("Compare engines").font_weight(FontWeight::SEMIBOLD))
                .child(self.tool(
                    "pair-modes",
                    "ellipsis",
                    "What the other panes do",
                    Op::Linked(Control::Modes),
                    cx,
                )),
        );
        for (i, pane) in scene.panes.iter().enumerate() {
            content = content.child(self.engine_row(scene, pane, i, cx));
        }
        let color = if scene.waiting() {
            p.danger
        } else if paused {
            p.sub
        } else {
            p.accent
        };
        let ready = !paused || scene.can_lead(scene.leader());
        let modes = [
            (
                SEPARATE,
                Control::Separate,
                paused && !scene.waiting(),
                true,
            ),
            (FOLLOW, Control::Follow, !paused && !scene.mirrors(), ready),
            (MIRROR, Control::Mirror, scene.mirrors(), ready),
        ];
        let out = (0..scene.panes.len()).any(|i| matches!(scene.standing(i), Standing::LeftOut(_)));
        content = content
            .child(
                vbox()
                    .gap(px(5.))
                    .px(px(10.))
                    .py(px(9.))
                    .flex_none()
                    .child(
                        hbox()
                            .gap(px(6.))
                            .child(div().size(px(7.)).rounded_full().bg(color))
                            .child(caption(
                                if scene.waiting() {
                                    "Paused"
                                } else if paused {
                                    "Separate"
                                } else if !scene.interactive(scene.leader()) {
                                    "Loading"
                                } else if scene.mirrors() {
                                    "Mirroring clicks and typing"
                                } else {
                                    "Following"
                                },
                                color,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(p.sub)
                            .child(status(scene)),
                    ),
            )
            .when(out, |el| {
                el.child(
                    self.comparison_button("link-2", "Link again", Control::Mirror, cx)
                        .bg(p.field),
                )
            })
            .children(modes.map(|(label, control, on, ready)| {
                self.comparison_button(if on { "circle-dot" } else { "circle" }, label, control, cx)
                    .when(on || scene.waiting() && label == SEPARATE, |el| {
                        el.bg(p.active)
                    })
                    .when(!ready, |el| el.opacity(0.5).cursor_default())
            }))
            .when(scene.return_step().is_some(), |el| {
                el.child(self.comparison_button("house", "Return to start", Control::Return, cx))
            })
            .child(
                hbox()
                    .justify_center()
                    .w_full()
                    .h(px(34.))
                    .gap(px(8.))
                    .flex_none()
                    .child(self.tool(
                        "pair-smaller",
                        "minus",
                        "Zoom out",
                        Op::Linked(Control::Scale(-10)),
                        cx,
                    ))
                    .child(
                        center()
                            .id("reset-pair-zoom")
                            .w(px(58.))
                            .h(px(30.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label("Reset zoom")
                            .hover(move |c| c.bg(p.hover))
                            .child(format!("{}%", scene.zoom))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.run(Op::Linked(Control::Scale(0)), w, cx)
                            })),
                    )
                    .child(self.tool(
                        "pair-larger",
                        "plus",
                        "Zoom in",
                        Op::Linked(Control::Scale(10)),
                        cx,
                    )),
            )
            .child(self.comparison_button(
                "refresh-cw",
                "Restart comparison",
                Control::Reset(false),
                cx,
            ))
            .child(self.comparison_button("rotate-cw", "Reload pages", Control::Reload(false), cx));
        if scene.inspecting() {
            content =
                content.child(self.comparison_button("x", "Cancel capture", Control::Live, cx));
        } else if scene.panes.iter().all(Pane::has_content) {
            content = content.child(
                self.comparison_button("layers", "Compare pixels", Control::Inspect, cx)
                    .when(!scene.can_inspect(), |el| el.opacity(0.5).cursor_default()),
            );
        }
        if !scene.inspecting()
            && let Some(size) = scene.page_size()
        {
            content = content.child(self.size_picker(size, cx));
        }
        if scene.sample_available() {
            let (icon, label) = if scene.choosing_field() {
                ("x", "Cancel sample")
            } else {
                ("keyboard", "Insert “Café 42”")
            };
            content = content.child(self.comparison_button(icon, label, Control::Sample, cx));
        }
        if scene.capture_failed() {
            content = content.child(
                div()
                    .px(px(10.))
                    .text_size(px(12.))
                    .text_color(p.danger)
                    .child("Couldn’t capture a frame from every pane. Try again."),
            );
        }
        if !short {
            content = content.child(
                div()
                    .px(px(10.))
                    .pt(px(6.))
                    .text_color(p.sub)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(
                        if scene.site_input && scene.waiting() {
                            "Choose Use separately, then click a field in one pane. Use test data only."
                        } else if scene.site_input && paused {
                            "Click a text field to type in just that pane. Use test data only."
                        } else if scene.site_input {
                            "Use the panes separately to type in one of them. Use test data only."
                        } else if scene.guide_only() {
                            "Use the pointer and navigation keys. Typing is disabled in Ladybird. Use the panes separately to type in another one."
                        } else if paused {
                            "Choose an engine to lead. The other panes follow from the next page on."
                        } else if !scene.mirrors() {
                            "Each engine uses the accounts you’re signed in to in that engine."
                        } else if scene.keeps_keys() {
                            "Clicks run in every pane, with the accounts you’re signed in to in each engine. Typing stays in the leading pane, because Mellow can’t reliably check for private fields in Ladybird."
                        } else {
                            "Clicks and typing run in every pane, with the accounts you’re signed in to in each engine. Passwords and payment details stay in the leading pane."
                        },
                    ),
            );
        }
        self.comparison_rail(content, w, cx)
    }

    fn comparison_rail(&self, content: Div, w: &Window, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let mut rail = vbox()
            .absolute()
            .top_0()
            .h_full()
            .w(px(self.prefs.sidebar_width as f32))
            .px(px(9.))
            .pt(px(7.))
            .pb(px(8.))
            .id("comparison-sidebar")
            .occlude()
            .role(Role::Navigation)
            .aria_label("Engine comparison")
            .when(self.prefs.right_side, |e| e.right_0())
            .when(!self.prefs.right_side, |e| e.left_0())
            .child(self.top(w, cx))
            .child(
                div()
                    .id("compare-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            );
        if self.core.is_isolated() {
            rail = rail.child(self.tool("compare-lock", "lock", "Lock Space", Op::Lock, cx));
        }
        rail.child(
            self.comparison_button("x", "Close comparison", Control::End(false), cx)
                .bg(p.field),
        )
    }

    fn comparison_caption(
        &self,
        scene: &Comparison,
        pane: &Pane,
        i: usize,
        bounds: Rect,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        let lead = scene.linked() && scene.leader() == i;
        let paused = scene.waiting() && scene.stopped().is_some_and(|stop| stop.pane == i);
        let switch = scene.linked() && !lead && scene.can_lead(i);
        let state = scene.standing(i);
        let separate = !scene.linked() && scene.interactive(i);
        let select = separate && scene.focus != i;
        let dimensions = pane
            .css_viewport()
            .map(|(width, height)| format!("{width} × {height}"));
        let title = format!("{}  {}", pane.engine, engine_version(pane));
        let accessible_name = match &dimensions {
            Some(size) => format!("{title}, {size} CSS pixels"),
            None => title.clone(),
        };
        let color = if paused {
            p.danger
        } else if scene.linked() && !lead && !standing_label(state).is_empty() {
            standing_color(&p, true, state)
        } else if lead || switch || separate {
            p.accent
        } else {
            p.sub
        };
        let action = if paused {
            "Paused"
        } else if scene.linked() && !lead && !standing_label(state).is_empty() {
            standing_label(state)
        } else if switch {
            "Lead"
        } else if lead {
            "Leading"
        } else if select {
            "Select"
        } else if separate {
            "Selected"
        } else {
            ""
        };
        let mut label = place(bounds)
            .id(("test-view-label", i))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(7.))
            .overflow_hidden()
            .text_size(px(11.))
            .line_height(px(15.))
            .when(paused || lead, |el| {
                el.child(div().flex_none().size(px(6.)).rounded_full().bg(color))
            })
            .child(
                ellipsis(title.clone())
                    .text_color(p.ink)
                    .font_weight(FontWeight::MEDIUM),
            )
            .when_some(
                dimensions.filter(|_| bounds.size.width >= px(280.)),
                |el, size| el.child(caption(size, p.sub).flex_none()),
            )
            .when(
                scene.mirrors() && !matches!(state, Standing::LeftOut(_)),
                |el| el.child(caption("Mirror", p.accent).flex_none()),
            )
            .child(caption(action, color).flex_none());
        if switch || select {
            let action = if switch { "Lead with" } else { "Select" };
            label = label
                .role(Role::Button)
                .aria_label(format!("{action} {accessible_name}"))
                .cursor_pointer()
                .hover(move |el| el.bg(p.hover))
                .on_click(cx.listener(move |this, _, w, cx| {
                    // A mismatch may arrive between pointer down and up.
                    if select {
                        this.run(Op::Linked(Control::Select(i)), w, cx);
                    } else {
                        this.run(
                            Op::Linked(Control::Lead {
                                pane: i,
                                was_linked: true,
                            }),
                            w,
                            cx,
                        );
                    }
                }));
        } else {
            label = label
                .role(Role::Label)
                .aria_label(format!("{accessible_name} {action}"));
        }
        label
    }

    pub(super) fn draw_comparison(
        &mut self,
        mut root: Stateful<Div>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let scene = self.linked.as_mut().unwrap();
        scene.resize(self.content, w.scale_factor());
        let scene = self.linked.as_deref().unwrap();
        if let Some(view) = scene.inspection() {
            root = self.inspection_view(root, scene, view, w, cx);
        } else {
            root = self.live_comparison(root, scene, w, cx);
        }
        if let Some(dialog) = self.close_view(cx) {
            return root.child(dialog);
        }
        if self.menu.is_some() {
            root = root.child(self.render_menu(w, cx));
        }
        root
    }

    fn live_comparison(
        &self,
        mut root: Stateful<Div>,
        scene: &Comparison,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let p = self.theme;
        for (i, pane) in scene.panes.iter().enumerate() {
            let interactive = scene.interactive(i);
            let fixed = scene.page_size().and_then(PageSize::dimensions).is_some();
            let radius = px(if self.full || fixed { 0. } else { 10. });
            let mut card = place(pane.bounds)
                .id(("test-view", i))
                .role(Role::Document)
                .aria_label(pane.engine)
                .bg(p.canvas)
                .rounded(radius)
                .overflow_hidden()
                .cursor(if interactive {
                    pane.cursor
                } else {
                    CursorStyle::Arrow
                });
            if let Some(frame) = &pane.image {
                card = card.child(
                    img(frame.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Fill)
                        .rounded(radius),
                );
            }
            #[cfg(all(target_os = "macos", feature = "native-webkit"))]
            if let Some(view) = pane.native_view(w, cx) {
                // Capture physical input in GPUI. Replaying a checked event
                // directly in WKWebView must not also deliver its raw click.
                root = root.child(place(pane.bounds).overflow_hidden().child(view));
                card = card.bg(gpui::transparent_black()).occlude();
            }
            if pane.failed {
                let label = format!("Retry {}", pane.engine);
                card = card.child(
                    center().absolute().inset_0().size_full().child(
                        hbox()
                            .id(("retry-pane", i))
                            .role(Role::Button)
                            .aria_label(label.clone())
                            .rounded(px(9.))
                            .bg(p.panel)
                            .text_color(p.ink)
                            .py(px(10.))
                            .px(px(13.))
                            .gap(px(7.))
                            .cursor_pointer()
                            .hover(move |row| row.bg(p.active))
                            .child(icon("rotate-cw", 15.).text_color(p.accent))
                            .child(ellipsis(label))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.run(Op::Linked(Control::Retry(i)), w, cx)
                            })),
                    ),
                );
            } else if !pane.has_content() || pane.stalled() {
                let label = if pane.stalled() {
                    format!("{} isn’t responding.", pane.engine)
                } else if pane.empty() {
                    format!("{} didn’t open this address.", pane.engine)
                } else {
                    format!("Starting {}…", pane.engine)
                };
                card = card.child(
                    center().absolute().inset_0().size_full().child(
                        div()
                            .rounded(px(9.))
                            .bg(p.panel)
                            .py(px(8.))
                            .px(px(13.))
                            .child(label),
                    ),
                );
            }
            if i == scene.focus {
                let entity = cx.entity();
                let focus = self.focus.clone();
                card = card.child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, cx| {
                            w.handle_input(&focus, ElementInputHandler::new(b, entity), cx);
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                );
            }
            if interactive {
                card = card
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                            this.focus.focus(w, cx);
                            if let Some(scene) = &mut this.linked {
                                // Panes have no tabs of their own, so a
                                // modifier makes no difference to a link.
                                scene.press(i, e.position);
                            }
                            cx.notify();
                        }),
                    )
                    .on_scroll(cx.listener(move |this, e: &ScrollEvent, _, cx| {
                        let d = e.delta.pixel_delta(px(40.));
                        if let Some(scene) = &mut this.linked {
                            if e.modifiers.control || e.modifiers.platform {
                                scene.change_zoom(if d.y > px(0.) { 10 } else { -10 });
                            } else {
                                let units = |v: Pixels| (-f32::from(v)).round() as i16;
                                let wheel = matches!(e.delta, ScrollDelta::Lines(_));
                                scene.scroll(i, e.position, units(d.x), units(d.y), wheel);
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }));
            }
            if scene.linked() && scene.leader() == i || !scene.linked() && scene.focus == i {
                card = card.child(
                    div()
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius)
                        .border_1()
                        .border_color(p.accent),
                );
            }
            if scene.waiting() {
                card = card.child(
                    div()
                        .absolute()
                        .inset_0()
                        .size_full()
                        .bg(rgba(0x15192c18))
                        .rounded(radius),
                );
            }
            if scene.leader() == i
                && let Some(at) = scene.mismatch_point()
            {
                let (x, y) = at.pixels(
                    f32::from(pane.bounds.size.width) as f64,
                    f32::from(pane.bounds.size.height) as f64,
                );
                // Keep the middle transparent so small controls remain visible.
                for (radius, width, color) in [
                    (16., 1., 0x251d18),
                    (15., 4., 0xffa242),
                    (11., 1., 0x251d18),
                ] {
                    card = card.child(
                        div()
                            .absolute()
                            .left(px(x as f32 - radius))
                            .top(px(y as f32 - radius))
                            .size(px(2. * radius))
                            .rounded_full()
                            .border(px(width))
                            .border_color(rgb(color)),
                    );
                }
            }
            root = root.child(card);
            if let Some(bounds) = pane.caption {
                root = root.child(self.comparison_caption(scene, pane, i, bounds, cx));
            }
        }
        root.child(self.comparison_sidebar(scene, w, cx))
    }

    pub(super) fn comparison_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let k = &e.keystroke;
        let cmd = keys::shortcut(k.modifiers, cfg!(target_os = "macos"));
        let name = k.key.as_str();
        let Some(scene) = self.linked.as_mut() else {
            return;
        };
        if cmd && name == "d" && !k.modifiers.shift {
            if !e.is_held {
                if scene.inspecting() {
                    scene.exit_inspection(cx);
                } else {
                    scene.inspect(false);
                }
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(view) = scene.inspection() {
            let action = match name {
                "escape" => Some(Control::Live),
                "w" if cmd => Some(Control::End(false)),
                "space" if !cmd => Some(Control::Originals),
                "1" | "2" | "3" | "4" if cmd && !k.modifiers.shift => {
                    let i = usize::from(name.as_bytes()[0] - b'1');
                    (i < scene.panes.len() && i != view.reference())
                        .then_some(Control::Reference(i))
                }
                _ => None,
            };
            if !e.is_held
                && let Some(control) = action
            {
                self.run(Op::Linked(control), w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if scene.inspecting() {
            if !e.is_held && name == "escape" {
                scene.exit_inspection(cx);
                cx.notify();
            } else if !e.is_held && cmd && name == "w" {
                self.run(Op::Linked(Control::End(false)), w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if !k.modifiers.shift {
            let history = if k.modifiers.alt && !k.modifiers.control && !k.modifiers.platform {
                match name {
                    "left" => Some(false),
                    "right" => Some(true),
                    _ => None,
                }
            } else if cfg!(target_os = "macos") && k.modifiers.platform && !k.modifiers.alt {
                match name {
                    "[" => Some(false),
                    "]" => Some(true),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(forward) = history {
                if !e.is_held {
                    self.run(Op::Linked(Control::History(forward)), w, cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        if name == "escape" && scene.choosing_field() {
            if !e.is_held {
                scene.toggle_sample();
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        // Escape belongs to the pages, which can have dialogs of their own.
        // The built-in test pages have none.
        if cmd && name == "w" || name == "escape" && (scene.guide_only() || scene.site_input) {
            if !e.is_held {
                self.run(Op::Linked(Control::End(false)), w, cx);
            }
            return;
        }
        if cmd {
            match name {
                "1" | "2" | "3" | "4" if !e.is_held && !k.modifiers.shift => {
                    let pane = usize::from(name.as_bytes()[0] - b'1');
                    if !scene.linked() {
                        scene.select_pane(pane);
                    } else if pane < scene.panes.len() && pane != scene.leader() {
                        scene.resume(pane);
                    }
                }
                "k" if k.modifiers.shift && !e.is_held => {
                    let control = if scene.mirrors() {
                        Control::Follow
                    } else {
                        Control::Mirror
                    };
                    self.run(Op::Linked(control), w, cx);
                    return;
                }
                "y" if k.modifiers.shift && !e.is_held && scene.linked() => {
                    self.run(Op::Linked(Control::Sample), w, cx);
                    return;
                }
                "m" if k.modifiers.shift && !e.is_held => {
                    self.run(Op::Linked(Control::Viewport(1)), w, cx);
                    return;
                }
                "=" | "+" => scene.change_zoom(10),
                "-" => scene.change_zoom(-10),
                "0" => scene.change_zoom(0),
                "r" if !e.is_held => {
                    self.run(Op::Linked(Control::Reload(k.modifiers.shift)), w, cx);
                    return;
                }
                "a" => scene.keyboard(Web::Edit(WebEdit::SelectAll)),
                "z" if k.modifiers.shift => scene.keyboard(Web::Edit(WebEdit::Redo)),
                "z" => scene.keyboard(Web::Edit(WebEdit::Undo)),
                "y" => scene.keyboard(Web::Edit(WebEdit::Redo)),
                "c" | "x" if !k.modifiers.shift => {
                    if !scene.selection().is_empty() {
                        let text = scene.selection().to_owned();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    scene.keyboard(Web::Edit(if name == "x" {
                        WebEdit::Cut
                    } else {
                        WebEdit::Copy
                    }));
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                        && !text.is_empty()
                        && text.len() <= mellow_host::MAX_TEXT
                    {
                        scene.keyboard(Web::Paste(text));
                    }
                }
                _ => {}
            }
        } else if let Some(event) = keys::key(k, true) {
            if cfg!(target_os = "windows")
                && !k.modifiers.alt
                && k.key_char.is_some()
                && let Web::Key {
                    code, modifiers, ..
                } = &event
            {
                scene.char_key = Some((*code, *modifiers));
                return;
            }
            scene.keyboard(event);
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }
}
