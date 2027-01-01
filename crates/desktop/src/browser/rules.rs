//! **My rules** is plain text, one rule per line. Good lines are saved when
//! others have errors. The text never leaves the Space it belongs to, and a
//! lock drops it together with its undo steps.
use super::*;
use std::ops::Range;

const ROW: f32 = 19.;
const SIZE: f32 = 12.5;
const GUTTER: f32 = 44.;
/// The model refuses more than this, see `Filters::valid`.
const LIMIT: usize = 48 * 1024;

/// The painted part of the text. Lines outside it are never shaped.
#[derive(Default)]
pub(super) struct Area {
    bounds: Option<Rect>,
    lines: Vec<(usize, usize, ShapedLine)>,
    top: Pixels,
    left: Pixels,
    /// Bring the caret into view on the next frame.
    pub follow: bool,
}

impl Area {
    pub fn hit(&self, line: &Line, p: Pos) -> Option<usize> {
        let bounds = self.bounds?;
        let y = (p.y - bounds.top() + self.top).max(px(0.));
        let row = (f32::from(y) / ROW) as usize;
        if let Some((_, start, shape)) = self.lines.iter().find(|(n, ..)| *n == row) {
            return Some(start + shape.closest_index_for_x(p.x - bounds.left() + self.left));
        }
        Some(
            line.rows()
                .nth(row)
                .map_or(line.text().len(), |row| row.start),
        )
    }

    /// Where an input method shows its window.
    pub fn bounds_of(&self, bytes: &Range<usize>) -> Option<Rect> {
        let bounds = self.bounds?;
        let Some((row, start, shape)) = self
            .lines
            .iter()
            .rfind(|(_, start, _)| *start <= bytes.start)
        else {
            return Some(bounds);
        };
        let x = |n: usize| shape.x_for_index(n.saturating_sub(*start).min(shape.len()));
        let (from, to) = (x(bytes.start), x(bytes.end));
        Some(Bounds::new(
            point(
                bounds.left() + from - self.left,
                bounds.top() + px(*row as f32 * ROW) - self.top,
            ),
            size((to - from).max(px(1.)), px(ROW)),
        ))
    }
}

/// Rules are easier to compare when every character has the same width.
fn fixed_width(w: &Window) -> SharedString {
    static FOUND: std::sync::OnceLock<Option<&str>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let names = w.text_system().all_font_names();
            [
                "Menlo",
                "Consolas",
                "JetBrains Mono",
                "DejaVu Sans Mono",
                "Noto Sans Mono",
                "Liberation Mono",
            ]
            .into_iter()
            .find(|name| names.iter().any(|have| have == name))
        })
        .map_or_else(|| w.text_style().font().family, Into::into)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Focus {
    Text,
    Trust,
    Cancel,
    Save,
}

pub(super) struct Editor {
    space: String,
    /// The text as the session has it, without the refused lines.
    opened: String,
    /// The text as it was last submitted.
    saved: String,
    /// The refused lines by their text, so a mark moves along with its line
    /// and goes away once the line is changed.
    errors: Vec<(String, String)>,
    focus: Focus,
    /// Escape was pressed once with unsaved changes.
    warned: bool,
}

impl Editor {
    pub fn new(space: String, saved: String) -> Self {
        Self {
            space,
            opened: saved.clone(),
            saved,
            errors: vec![],
            focus: Focus::Text,
            warned: false,
        }
    }
}

fn marked<'a>(errors: &'a [(String, String)], line: &str) -> Option<&'a str> {
    errors
        .iter()
        .find(|(text, _)| text == line)
        .map(|(_, reason)| reason.as_str())
}

impl Browser {
    pub(super) fn rules_changed(&self) -> bool {
        self.rules
            .as_ref()
            .is_some_and(|rules| rules.saved != self.field.line.text())
    }

    pub(super) fn open_rules(&mut self) {
        let space = self.sidebar.space_id.clone();
        let text = self
            .filters()
            .map(|filters| filters.rules.clone())
            .unwrap_or_default();
        self.field.line = Line::area(&text, LIMIT);
        self.field.area = Area::default();
        self.rules = Some(Editor::new(space, text));
    }

    /// A click beside the card or Escape never throws changes away at once.
    fn leave_rules(&mut self) {
        let changed = self.rules_changed();
        let Some(rules) = &mut self.rules else {
            return;
        };
        if changed && !rules.warned {
            rules.warned = true;
        } else {
            self.dismiss();
        }
    }

    fn press_rules(&mut self, focus: Focus, w: &mut Window, cx: &mut Cx) {
        match focus {
            Focus::Text => {}
            Focus::Trust => self.trust_rules(),
            Focus::Cancel => self.dismiss(),
            Focus::Save => self.save_rules(w, cx),
        }
    }

    fn trust_rules(&mut self) {
        let Some(filters) = self.filters() else {
            return;
        };
        let space = self.sidebar.space_id.clone();
        if let Err(error) = self
            .blocking_owned()
            .set_rules_trusted(space, !filters.rules_trusted)
        {
            self.tell(error.to_string());
        }
        self.send_rules();
    }

    fn save_rules(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.field.saving {
            return;
        }
        let Some(rules) = &mut self.rules else {
            return;
        };
        rules.warned = false;
        rules.focus = Focus::Text;
        let (space, opened) = (rules.space.clone(), rules.opened.clone());
        let text = self.field.line.text().to_owned();
        self.field.hold(&self.composition);
        w.notify_text_input_changed(&self.focus);
        let settings = self.blocking_owned();
        let owner = Arc::downgrade(&self.core);
        let editor = Arc::downgrade(&self.field.session);
        let sent = text.clone();
        cx.notify();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { settings.save_edited_rules(space, opened, sent) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.sidebar.locked
                    || !owner.ptr_eq(&Arc::downgrade(&this.core))
                    || !editor.ptr_eq(&Arc::downgrade(&this.field.session))
                {
                    return;
                }
                this.field.saving = false;
                match result {
                    Ok(errors) if errors.is_empty() => {
                        this.dismiss();
                        this.tell("Rules saved. They apply to pages you open from now on.");
                    }
                    Ok(errors) => {
                        let lines: Vec<_> = text.split('\n').collect();
                        let bad: Vec<_> = errors
                            .into_iter()
                            .filter_map(|error| {
                                let line = lines.get((error.line as usize).checked_sub(1)?)?;
                                Some(((*line).to_owned(), error.reason))
                            })
                            .collect();
                        if let Some(rules) = &mut this.rules {
                            rules.opened = lines
                                .iter()
                                .filter(|line| marked(&bad, line).is_none())
                                .copied()
                                .collect::<Vec<_>>()
                                .join("\n");
                            rules.saved = text.clone();
                            rules.errors = bad;
                        }
                        this.next_error();
                    }
                    Err(error) => this.tell(error.to_string()),
                }
                this.send_rules();
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn fail_rule(&mut self, line: &str, reason: &str) {
        let rules = self.rules.as_mut().unwrap();
        rules.errors.push((line.into(), reason.into()));
        self.next_error();
    }

    /// Put the caret on the next refused line.
    fn next_error(&mut self) {
        let Some(rules) = &self.rules else {
            return;
        };
        let row = self.field.line.row();
        let text = self.field.line.text();
        let bad: Vec<_> = self
            .field
            .line
            .rows()
            .enumerate()
            .filter(|(_, line)| marked(&rules.errors, &text[line.clone()]).is_some())
            .collect();
        if let Some((_, line)) = bad.iter().find(|(n, _)| *n > row).or(bad.first()) {
            let end = line.end;
            self.field.line.place(end, false);
            self.field.woke();
        }
    }

    pub(super) fn rules_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let k = &e.keystroke;
        let cmd = keys::shortcut(k.modifiers, cfg!(target_os = "macos"));
        let shift = k.modifiers.shift;
        let Some(rules) = &mut self.rules else {
            return;
        };
        let typing = rules.focus == Focus::Text;
        match k.key.as_str() {
            _ if self.field.line.mark().is_some() => return,
            "escape" => self.leave_rules(),
            "enter" | "s" if cmd => {
                if !e.is_held {
                    self.save_rules(w, cx);
                }
            }
            "f8" => self.next_error(),
            "tab" => {
                let order = [Focus::Text, Focus::Trust, Focus::Cancel, Focus::Save];
                let at = order.iter().position(|f| *f == rules.focus).unwrap_or(0);
                let step = if shift { order.len() - 1 } else { 1 };
                rules.focus = order[(at + step) % order.len()];
                w.notify_text_input_changed(&self.focus);
            }
            "enter" | "space" if !typing => {
                if !e.is_held {
                    let focus = rules.focus;
                    self.press_rules(focus, w, cx);
                }
            }
            _ if !typing => {}
            "enter" => {
                self.field.line.insert(None, "\n", None);
                self.changed(w, cx);
            }
            key @ ("up" | "down" | "pageup" | "page-up" | "pagedown" | "page-down") => {
                let page = self
                    .field
                    .area
                    .bounds
                    .map_or(10., |b| f32::from(b.size.height) / ROW - 1.);
                let rows = match key {
                    "up" => -1,
                    "down" => 1,
                    "pageup" | "page-up" => -(page as isize),
                    _ => page as isize,
                };
                self.field.line.climb(rows, shift);
                self.field.woke();
                w.notify_text_selection_changed(&self.focus);
            }
            _ => {
                if !self.field_key(k, w, cx) {
                    // The platform inserts the text, also with a dead key.
                    return;
                }
            }
        }
        if let Some(rules) = &mut self.rules
            && k.key != "escape"
        {
            rules.warned = false;
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Typed text goes to the editor only while the editor has the focus.
    pub(super) fn rules_take_text(&self) -> bool {
        self.rules
            .as_ref()
            .is_none_or(|rules| rules.focus == Focus::Text)
    }

    fn rules_text(&mut self, height: f32, announced: bool, cx: &mut Cx) -> Stateful<Div> {
        let p = self.theme;
        let rows: Vec<_> = self.field.line.rows().collect();
        let most = px((rows.len() as f32 * ROW - height).max(0.));
        let area = &mut self.field.area;
        if area.follow {
            let caret = px(self.field.line.row() as f32 * ROW);
            area.top = area.top.min(caret).max(caret + px(ROW - height));
        }
        area.top = area.top.clamp(px(0.), most);
        let top = area.top;
        let first = (f32::from(top) / ROW) as usize;
        let shown = (height / ROW) as usize + 2;
        let errors = self.rules.as_ref().map_or(&[][..], |rules| &rules.errors);
        let text = self.field.line.text();
        let lines: Vec<_> = rows
            .iter()
            .enumerate()
            .skip(first)
            .take(shown)
            .map(|(n, row)| {
                let line = &text[row.clone()];
                (
                    n,
                    row.start,
                    line.to_owned(),
                    marked(errors, line).is_some(),
                )
            })
            .collect();
        let selection = self.field.line.selected();
        let mark = self.field.line.mark();
        let caret = self.field.line.caret();
        let caret_row = self.field.line.row();
        let (follow, left) = (self.field.area.follow, self.field.area.left);
        let typing = announced && self.rules_take_text();
        let lit = self.field.lit && !self.field.saving && typing;
        let focus = self.focus.clone();
        let entity = cx.entity();
        div()
            .id("my-rules")
            .role(Role::MultilineTextInput)
            .aria_label("My rules, one per line")
            .aria_value(text.to_owned())
            .when(self.field.saving, |el| {
                el.a11y_synthetic_children(|tree| tree.parent_node().set_read_only())
            })
            .when(typing && !self.field.saving, |el| {
                el.aria_active_descendant()
            })
            .w_full()
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .cursor_text()
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let delta = e.delta.pixel_delta(px(ROW));
                this.field.area.top -= delta.y;
                this.field.area.left = (this.field.area.left - delta.x).max(px(0.));
                this.field.area.follow = false;
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if this.field.saving {
                        return;
                    }
                    if let Some(rules) = &mut this.rules {
                        rules.focus = Focus::Text;
                    }
                    if let Some(at) = this.field.area.hit(&this.field.line, e.position) {
                        match e.click_count {
                            1 => this.field.line.place(at, e.modifiers.shift),
                            2 => this.field.line.word(at),
                            _ => {
                                this.field.line.place(at, false);
                                this.field.line.edge(false, false, false);
                                this.field.line.edge(true, false, true);
                            }
                        }
                    }
                    this.field.dragging = e.click_count == 1;
                    this.focus.focus(w, cx);
                    this.field.lit = true;
                    w.notify_text_selection_changed(&this.focus);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |_, w, _| {
                        let font = Font {
                            family: fixed_width(w),
                            ..w.text_style().font()
                        };
                        let shape = |text: String, color: Rgba, w: &mut Window| {
                            let run = TextRun {
                                len: text.len(),
                                font: font.clone(),
                                color: color.into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            w.text_system()
                                .shape_line(text.into(), px(SIZE), &[run], None)
                        };
                        lines
                            .into_iter()
                            .map(|(n, start, text, bad)| {
                                let color = if bad { p.danger } else { p.quiet };
                                let number = shape((n + 1).to_string(), color, w);
                                (n, start, bad, number, shape(text, p.ink, w))
                            })
                            .collect::<Vec<_>>()
                    },
                    move |b, lines, w, cx| {
                        let inner = Bounds::new(
                            point(b.left() + px(GUTTER), b.top()),
                            size(b.size.width - px(GUTTER + 8.), b.size.height),
                        );
                        w.handle_input(&focus, ElementInputHandler::new(inner, entity.clone()), cx);
                        let mut left = left;
                        if follow
                            && let Some((_, start, _, _, shape)) =
                                lines.iter().find(|(n, ..)| *n == caret_row)
                        {
                            let x = shape.x_for_index(caret - start);
                            left = left.min(x).max(x - inner.size.width + px(4.));
                        }
                        for (n, start, bad, number, shape) in &lines {
                            let y = b.top() + px(*n as f32 * ROW) - top;
                            let line = Bounds::new(point(b.left(), y), size(b.size.width, px(ROW)));
                            if *bad {
                                w.paint_quad(fill(
                                    line,
                                    Rgba {
                                        a: 0.11,
                                        ..p.danger
                                    },
                                ));
                            }
                            let x = b.left() + px(GUTTER - 12.) - number.width;
                            let _ =
                                number.paint(point(x, y), px(ROW), TextAlign::Left, None, w, cx);
                            w.with_content_mask(Some(ContentMask { bounds: inner }), |w| {
                                let origin = point(inner.left() - left, y);
                                let end = start + shape.len();
                                let at = |n: usize| {
                                    origin.x + shape.x_for_index(n.clamp(*start, end) - start)
                                };
                                if !selection.is_empty()
                                    && selection.start <= end
                                    && selection.end > *start
                                {
                                    // A selected line break shows as a short block.
                                    let more = if selection.end > end { px(6.) } else { px(0.) };
                                    let from = at(selection.start);
                                    let width = at(selection.end) + more - from;
                                    w.paint_quad(fill(
                                        Bounds::new(point(from, y), size(width, px(ROW))),
                                        Rgba {
                                            a: 0.23,
                                            ..p.accent
                                        },
                                    ));
                                }
                                if let Some(mark) = &mark
                                    && mark.start < end
                                    && mark.end > *start
                                {
                                    let from = at(mark.start);
                                    w.paint_quad(fill(
                                        Bounds::new(
                                            point(from, y + px(ROW - 2.)),
                                            size(at(mark.end) - from, px(1.)),
                                        ),
                                        p.accent,
                                    ));
                                }
                                let _ = shape.paint(origin, px(ROW), TextAlign::Left, None, w, cx);
                                if lit && *n == caret_row && selection.is_empty() {
                                    w.paint_quad(fill(
                                        Bounds::new(
                                            point(at(caret), y + px(2.)),
                                            size(px(1.5), px(ROW - 4.)),
                                        ),
                                        p.accent,
                                    ));
                                }
                            });
                        }
                        entity.update(cx, |this, _| {
                            let area = &mut this.field.area;
                            area.bounds = Some(inner);
                            area.left = left;
                            area.follow = false;
                            area.lines = lines
                                .into_iter()
                                .map(|(n, start, _, _, shape)| (n, start, shape))
                                .collect();
                        });
                    },
                )
                .size_full(),
            )
    }

    pub(super) fn rules_view(&mut self, window: &Window, cx: &mut Cx) -> AnyElement {
        let p = self.theme;
        let view = window.viewport_size();
        let width = (f32::from(view.width) - 40.).min(660.);
        let trusted = self.filters().is_some_and(|filters| filters.rules_trusted);
        let announced = self.announces_choice();
        let Some(rules) = &self.rules else {
            return div().into_any_element();
        };
        let focus = rules.focus;
        let text = self.field.line.text();
        let bad: Vec<_> = self
            .field
            .line
            .rows()
            .enumerate()
            .filter_map(|(n, row)| {
                marked(&rules.errors, &text[row]).map(|why| format!("Line {}: {why}", n + 1))
            })
            .collect();
        let status = if self.field.saving {
            Some(("Saving…".to_owned(), p.sub))
        } else if rules.warned {
            Some((
                "You have unsaved changes. Press Esc again to discard them.".into(),
                p.danger,
            ))
        } else if !bad.is_empty() {
            let n = bad.len();
            Some((
                format!(
                    "{n} {} saved. The other rules are in use.",
                    if n == 1 {
                        "line wasn’t"
                    } else {
                        "lines weren’t"
                    }
                ),
                p.danger,
            ))
        } else {
            None
        };
        // Everything around the text has a fixed height, see below.
        let extra = if bad.is_empty() {
            0.
        } else {
            bad.len().min(3) as f32 * 18. + 8.
        };
        let height = (f32::from(view.height) - 330. - extra).clamp(ROW * 3., ROW * 15.);
        let ring = |on: bool, color: Rgba| if on { color } else { rgba(0) };
        let button =
            |id: &'static str, label: &'static str, key: &'static str, to: Focus, cx: &mut Cx| {
                let primary = to == Focus::Save;
                div()
                    .p(px(2.))
                    .rounded(px(11.))
                    .border_1()
                    .border_color(ring(focus == to, p.accent))
                    .child(
                        center()
                            .id(id)
                            .role(Role::Button)
                            .aria_label(label)
                            .when(announced && focus == to, |el| el.aria_active_descendant())
                            .cursor_pointer()
                            .rounded(px(8.))
                            .h(px(33.))
                            .px(px(15.))
                            .gap(px(9.))
                            .font_weight(FontWeight::MEDIUM)
                            .when(primary, |el| el.bg(p.accent).text_color(p.panel))
                            .when(!primary, |el| el.bg(p.field))
                            .hover(|el| el.opacity(0.85))
                            .child(label)
                            .when(primary, |el| el.child(keycap(key, p.panel)))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.press_rules(to, w, cx);
                                cx.notify();
                            })),
                    )
            };
        let save = if cfg!(target_os = "macos") {
            "⌘ S"
        } else {
            "Ctrl S"
        };
        let cancel = button("cancel-rules", "Cancel", "", Focus::Cancel, cx);
        let save = button("save-rules", "Save", save, Focus::Save, cx);
        let trust = hbox()
            .id("trust-rules")
            .role(Role::Switch)
            .aria_label(format!("Allow trusted rules. {TRUST}"))
            .aria_toggled(trusted.into())
            .when(announced && focus == Focus::Trust, |el| {
                el.aria_active_descendant()
            })
            .flex_none()
            .mx(px(16.))
            .mt(px(10.))
            .px(px(9.))
            .py(px(7.))
            .gap(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(ring(focus == Focus::Trust, p.accent))
            .cursor_pointer()
            .hover(|el| el.bg(p.hover))
            .child(
                icon(if trusted { "check" } else { "square" }, 15.).text_color(if trusted {
                    p.accent
                } else {
                    p.sub
                }),
            )
            .child(
                vbox()
                    .flex_1()
                    .min_w_0()
                    .child("Allow trusted rules")
                    .child(caption(TRUST, p.sub)),
            )
            .child(caption(if trusted { "On" } else { "Off" }, p.quiet))
            .on_click(cx.listener(|this, _, _, cx| {
                this.trust_rules();
                cx.notify();
            }));
        let title = if self.core.is_isolated() {
            "My rules in this Space"
        } else {
            "My rules"
        };
        let input = self.rules_text(height, announced, cx);
        let card = popup_card(p)
            .id("rules-card")
            .role(Role::Dialog)
            .aria_label(title)
            .occlude()
            .w(px(width))
            .rounded(px(17.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                vbox()
                    .px(px(20.))
                    .pt(px(18.))
                    .pb(px(12.))
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.sub)
                            .child("One rule per line, in the same format as uBlock Origin."),
                    ),
            )
            .child(
                div()
                    .border_y_1()
                    .border_color(p.line)
                    .bg(p.field)
                    .py(px(8.))
                    .child(input),
            )
            .children(status.map(|(label, color)| {
                div()
                    .id("rules-status")
                    .role(Role::Status)
                    .aria_label(
                        std::iter::once(label.clone())
                            .chain(bad.iter().cloned())
                            .collect::<Vec<_>>()
                            .join(" "),
                    )
                    .px(px(20.))
                    .pt(px(10.))
                    .text_size(px(12.))
                    .text_color(color)
                    .child(label)
            }))
            .when(!bad.is_empty(), |card| {
                card.child(
                    vbox()
                        .id("rule-errors")
                        .max_h(px(62.))
                        .overflow_y_scroll()
                        .px(px(20.))
                        .pt(px(4.))
                        .text_size(px(12.))
                        .text_color(p.sub)
                        .children(
                            bad.into_iter()
                                .map(|line| div().flex_none().truncate().child(line)),
                        ),
                )
            })
            .child(trust)
            .child(
                hbox()
                    .justify_end()
                    .gap(px(6.))
                    .px(px(18.))
                    .py(px(13.))
                    .child(cancel)
                    .child(save),
            );
        div()
            .id("rules-shade")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .bg(rgba(if p.dark { 0x0b0c184d } else { 0x1013243d }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if !this.field.saving {
                        this.leave_rules();
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(card)
            .into_any_element()
    }
}

const TRUST: &str = "Trusted rules can change cookies and stored data on the sites you visit.";

#[cfg(test)]
mod unit {
    use super::marked;

    #[test]
    fn an_error_stays_with_its_line_until_the_line_changes() {
        let errors = vec![("bad$$".to_owned(), "Unknown option".to_owned())];
        assert_eq!(marked(&errors, "bad$$"), Some("Unknown option"));
        assert_eq!(marked(&errors, "bad"), None);
    }
}
