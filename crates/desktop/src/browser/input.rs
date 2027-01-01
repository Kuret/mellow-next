use super::*;
use std::ops::Range;

pub(super) struct Field {
    pub session: Arc<()>,
    pub line: Line,
    /// The tab selected when this editor opened.
    pub tab: String,
    /// A peer can move the selected page to another Space while New tab is open.
    pub new_tab_space: Option<String>,
    pub rename: Option<Arc<mellow_session::RenameTicket>>,
    /// The tab position and layout “Split with…” opened on.
    pub split: Option<selection::SplitFrom>,
    pub current_name: Option<String>,
    /// A submitted name is waiting for the session writer. The text stays
    /// here until the save succeeds. Closing the editor clears this.
    pub saving: bool,
    pub dragging: bool,
    /// Where the lines of “My rules” were painted.
    pub area: rules::Area,
    image: Option<(Rect, ShapedLine)>,
    scroll: Pixels,
    pub lit: bool,
    blink: Instant,
}
impl Default for Field {
    fn default() -> Self {
        Self {
            session: Arc::new(()),
            line: Line::default(),
            tab: String::new(),
            new_tab_space: None,
            rename: None,
            split: None,
            current_name: None,
            saving: false,
            dragging: false,
            area: Default::default(),
            image: None,
            scroll: px(0.),
            lit: true,
            blink: Instant::now(),
        }
    }
}
impl Field {
    /// Show the caret after it moved.
    pub fn woke(&mut self) {
        self.lit = true;
        self.blink = Instant::now();
        self.area.follow = true;
    }
    pub fn pulse(&mut self) -> bool {
        if self.blink.elapsed() < Duration::from_millis(530) {
            return false;
        }
        self.blink = Instant::now();
        self.lit = !self.lit;
        self.line.selected().is_empty()
    }
    /// A peer can close the tab under an open editor, which moves the
    /// selection to a neighbour. An address typed over one tab never
    /// replaces another.
    pub fn over(&self, active: &str) -> bool {
        self.tab == active
    }
    /// Freeze the submitted text. It already contains any marked text, so
    /// the input method's own commit must not add it a second time.
    pub fn hold(&mut self, ime: &preedit::Composition) {
        self.saving = true;
        self.dragging = false;
        self.line.unmark();
        if ime.pending() {
            ime.refuse();
        }
    }
    /// Text from the platform. False when nothing was changed.
    fn commit(&mut self, r: Option<Range<usize>>, s: &str) -> bool {
        if self.saving || s.is_empty() && r.is_none() && self.line.mark().is_none() {
            return false;
        }
        self.line.insert(r, s, None);
        true
    }
    /// A composition that starts over a pending save belongs to no editor.
    /// Its commit can arrive after this one closed and must not reach the page.
    fn refuses_preedit(&self, ime: &preedit::Composition) -> bool {
        if self.saving {
            ime.refuse();
        }
        self.saving
    }
    fn hit(&self, p: Pos) -> usize {
        if let Some(index) = self.area.hit(&self.line, p) {
            return index;
        }
        self.image.as_ref().map_or(0, |(b, line)| {
            line.closest_index_for_x(p.x - b.left() + self.scroll)
                .min(self.line.text().len())
        })
    }
}

impl Browser {
    pub(super) fn changed(&mut self, w: &mut Window, cx: &mut Cx) {
        self.field.woke();
        self.visits.edited();
        let entries = self.choices();
        self.choice.pick(&entries, 0);
        self.choice_scroll.set_offset(Point::default());
        self.choice_scroll.scroll_to_item(0);
        w.notify_text_input_changed(&self.focus);
        if matches!(self.editing, Some(Sheet::Find)) {
            self.web(Web::Find {
                text: self.field.line.text().into(),
                forward: true,
                next: false,
            });
        }
        self.load_visits(cx);
        cx.notify();
    }
    pub(super) fn field_drag(&mut self, p: Pos, w: &mut Window, cx: &mut Cx) {
        if self.field.dragging {
            let i = self.field.hit(p);
            self.field.line.place(i, true);
            w.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
    }
    pub(super) fn text_field(
        &self,
        placeholder: &'static str,
        pt: f32,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let entity = cx.entity();
        let p = self.theme;
        let display = if self.field.line.text().is_empty() {
            placeholder
        } else {
            self.field.line.text()
        }
        .to_owned();
        let empty = self.field.line.text().is_empty();
        let sel = self.field.line.selected();
        let marker = self.field.line.mark();
        let caret = self.field.line.caret();
        let lit = self.field.lit && !self.field.saving;
        let focus = self.focus.clone();
        let prev = self.field.scroll;
        div()
            .id("edit-line")
            .role(Role::TextInput)
            .aria_label(placeholder)
            .aria_value(self.field.line.text().to_owned())
            .when(self.field.saving, |el| {
                el.a11y_synthetic_children(|tree| tree.parent_node().set_read_only())
            })
            .flex_1()
            .min_w_0()
            .h(px(pt + 12.))
            .overflow_hidden()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if this.field.saving {
                        return;
                    }
                    this.focus_answer();
                    this.choice.edit();
                    let i = this.field.hit(e.position);
                    match e.click_count {
                        1 => this.field.line.place(i, e.modifiers.shift),
                        2 => this.field.line.word(i),
                        _ => this.field.line.all(),
                    }
                    this.field.dragging = e.click_count == 1;
                    this.focus.focus(w, cx);
                    w.notify_text_selection_changed(&this.focus);
                    this.field.lit = true;
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |_, w, _| {
                        let style = w.text_style();
                        let run = TextRun {
                            len: display.len(),
                            font: style.font(),
                            color: if empty { p.quiet } else { p.ink }.into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        w.text_system()
                            .shape_line(display.into(), px(pt), &[run], None)
                    },
                    move |b, line, w, cx| {
                        w.handle_input(&focus, ElementInputHandler::new(b, entity.clone()), cx);
                        let width = b.size.width - px(3.);
                        let x = line.x_for_index(caret);
                        let scroll = if empty {
                            px(0.)
                        } else {
                            prev.min(x)
                                .max(x - width)
                                .min((line.width - width).max(px(0.)))
                        };
                        let start = b.left() - scroll;
                        let origin = point(start, b.top());
                        let quad = |r: Range<usize>, y: Pixels, height: Pixels| {
                            let a = start + line.x_for_index(r.start);
                            let z = start + line.x_for_index(r.end);
                            Bounds::new(point(a, y), size((z - a).max(px(1.)), height))
                        };
                        if !sel.is_empty() {
                            w.paint_quad(fill(
                                quad(sel.clone(), b.top() + px(2.), b.size.height - px(4.)),
                                Rgba {
                                    a: 0.23,
                                    ..p.accent
                                },
                            ));
                        }
                        if let Some(mark) = marker {
                            w.paint_quad(fill(quad(mark, b.bottom() - px(2.), px(1.)), p.accent));
                        }
                        let _ = line.paint(origin, b.size.height, TextAlign::Left, None, w, cx);
                        if lit && sel.is_empty() && focus.is_focused(w) {
                            w.paint_quad(fill(
                                Bounds::new(
                                    point(start + x, b.top() + px(3.)),
                                    size(px(1.5), b.size.height - px(6.)),
                                ),
                                p.accent,
                            ));
                        }
                        entity.update(cx, |this, _| {
                            this.field.image = Some((b, line));
                            this.field.scroll = scroll;
                        });
                    },
                )
                .size_full(),
            )
    }
    pub(super) fn field_key(&mut self, k: &Keystroke, w: &mut Window, cx: &mut Cx) -> bool {
        let cmd = keys::shortcut(k.modifiers, cfg!(target_os = "macos"));
        let extend = k.modifiers.shift;
        let word = k.modifiers.control || k.modifiers.alt;
        let line = &mut self.field.line;
        let mut edited = false;
        match k.key.as_str() {
            "a" if cmd => line.all(),
            "x" | "c" if cmd => {
                if !line.selection().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(line.selection().into()));
                    if k.key == "x" {
                        line.insert(None, "", None);
                        edited = true;
                    }
                }
            }
            "v" if cmd => {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    line.insert(None, &text, None);
                    edited = true;
                }
            }
            "y" | "z" if cmd => {
                line.undo(k.key == "y" || extend);
                edited = true;
            }
            key @ ("home" | "end") => line.edge(key == "end", cmd, extend),
            "left" | "right" if k.modifiers.platform => line.place(
                if k.key == "right" {
                    line.text().len()
                } else {
                    0
                },
                extend,
            ),
            "left" | "right" => line.step(k.key == "right", extend, word),
            "backspace" | "delete" => {
                line.erase(k.key == "delete", word);
                edited = true;
            }
            _ => return false,
        }
        if edited {
            self.changed(w, cx);
        } else {
            self.choice.edit();
            self.field.woke();
            w.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
        true
    }
    pub(super) fn paste_page(&mut self, cx: &mut Cx) {
        if !self.login_field_ready() {
            self.typing = Some(login::Typing::Paused);
            return;
        }
        if self.tools_clipboard_blocked() {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            if text.len() > mellow_host::MAX_TEXT {
                self.tell("This paste is too large.");
                return;
            }
            self.web(Web::Paste(text));
        }
    }
}

impl EntityInputHandler for Browser {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjust: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<String> {
        (self.editing.is_some() || self.question_input()).then_some(())?;
        let line = &self.field.line;
        let bytes = line.bytes(range);
        *adjust = Some(line.utf16(bytes.clone()));
        Some(line.text()[bytes].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<UTF16Selection> {
        if self.editing.is_none() && !self.question_input() {
            self.text_focus()?;
            return Some(UTF16Selection {
                range: self.page_preedit().map_or(0..0, |(selection, _)| selection),
                reversed: false,
            });
        }
        let line = &self.field.line;
        Some(UTF16Selection {
            range: line.utf16(line.selected()),
            reversed: line.reversed(),
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Cx) {
        if (self.editing.is_some() || self.question_input()) && !self.field.saving {
            self.field.line.select(r);
            w.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Cx) -> Option<usize> {
        if self.editing.is_none() && !self.question_input() {
            self.text_focus()?;
            return Some(self.page_preedit().map_or(0, |(_, len)| len));
        }
        Some(self.field.line.text().encode_utf16().count())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Cx) -> Option<Range<usize>> {
        if self.editing.is_none() && !self.question_input() {
            return self.page_preedit().map(|(_, len)| 0..len);
        }
        let line = &self.field.line;
        Some(line.utf16(line.mark()?))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Cx) {
        self.review_composition(w);
        if self.composition.finish(self.input_target()) != preedit::ResultKind::Commit {
            return;
        }
        if self.editing.is_some() || self.question_input() {
            self.field.line.unmark();
            w.notify_text_input_changed(&self.focus);
            cx.notify();
        } else if self.text_focus().is_some() && self.accepts_typing(w) {
            self.compose_page(Web::FinishComposition, w, cx);
        }
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.review_composition(w);
        let kind = self.composition.finish(self.input_target());
        if kind == preedit::ResultKind::Stale
            || !w.is_window_active()
            || self.closing.is_some()
            || self.gate.is_some()
            || !self.accepts_typing(w)
            || (self.core.is_protected() && !self.core.protected_input())
        {
            return;
        }
        if self.editing.is_some() || self.question_input() {
            if self.field.commit(r, s) {
                self.changed(w, cx);
            }
            return;
        }
        if !self.page_input_allowed() {
            return;
        }
        if kind == preedit::ResultKind::Commit {
            let action = if s.is_empty() || s.len() > mellow_host::MAX_TEXT {
                Web::CancelComposition
            } else {
                Web::CommitComposition(s.into())
            };
            self.compose_page(action, w, cx);
            return;
        }
        if s.is_empty() || s.len() > mellow_host::MAX_TEXT {
            return;
        }
        if let Some(scene) = &mut self.linked {
            let action = keys::commit_char(&mut scene.char_key, s);
            scene.keyboard(action);
            return;
        }
        if let Some(page) = self.page_mut() {
            let action = keys::commit_char(&mut page.char_key, s);
            page.action(action);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.review_composition(w);
        if s.is_empty() {
            if self.composition.pending() {
                self.replace_text_in_range(r, "", w, cx);
            }
            return;
        }
        if self.field.refuses_preedit(&self.composition)
            || self.gate.is_some()
            || !self.accepts_typing(w)
            || !w.is_window_active()
            || (self.core.is_protected() && !self.core.protected_input())
        {
            return;
        }
        let Some(target) = self.input_target() else {
            return;
        };
        let n = s.encode_utf16().count();
        let selection = selection.unwrap_or(n..n);
        let Some(initial) = self.composition.begin(target, selection.clone(), n) else {
            return;
        };
        if self.editing.is_some() || self.question_input() {
            self.field.line.insert(r, s, Some(selection));
            self.changed(w, cx);
        } else {
            let update = (s.len() <= mellow_host::MAX_TEXT
                && selection.start <= selection.end
                && selection.end <= n)
                .then(|| Web::Compose {
                    text: s.into(),
                    start: selection.start as u32,
                    end: selection.end as u32,
                    initial,
                })
                .filter(Web::valid);
            if let Some(action) = update {
                self.compose_page(action, w, cx);
            } else {
                self.composition.abandon(None);
                self.compose_page(Web::CancelComposition, w, cx);
            }
        }
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        bounds: Rect,
        w: &mut Window,
        _: &mut Cx,
    ) -> Option<Rect> {
        if self.editing.is_none() && !self.question_input() {
            return Some(self.text_focus()?.anchor(bounds, w.mouse_position()));
        }
        let bytes = self.field.line.bytes(r);
        if let Some(found) = self.field.area.bounds_of(&bytes) {
            return Some(found);
        }
        let Some((b, image)) = &self.field.image else {
            return Some(bounds);
        };
        let x = image.x_for_index(bytes.start) - self.field.scroll;
        let end = image.x_for_index(bytes.end) - self.field.scroll;
        Some(Bounds::new(
            point(b.left() + x, b.top()),
            size((end - x).max(px(1.)), b.size.height),
        ))
    }
    fn character_index_for_point(&mut self, at: Pos, _: &mut Window, _: &mut Cx) -> Option<usize> {
        (self.editing.is_some() || self.question_input()).then_some(())?;
        let i = self.field.hit(at);
        Some(
            self.field.line.text()[..self.field.line.text().floor_char_boundary(i)]
                .encode_utf16()
                .count(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Field, Line, preedit::*};

    #[test]
    fn a_pending_name_ignores_platform_text_until_the_save_fails() {
        let ime = Composition::default();
        let mut field = Field {
            line: Line::new("Recipes"),
            ..Field::default()
        };
        assert!(field.commit(None, "Soup"));
        field.hold(&ime);
        // Typed text, a replacement and a deletion.
        assert!(!field.commit(None, "x"));
        assert!(!field.commit(Some(0..4), "Stew"));
        assert!(!field.commit(Some(0..4), ""));
        assert_eq!(field.line.text(), "Soup");
        field.saving = false;
        assert_eq!(ime.finish(None), ResultKind::Plain);
        assert!(field.commit(None, "s"));
        assert_eq!(field.line.text(), "Soups");
    }

    #[test]
    fn marked_text_is_submitted_once() {
        let ime = Composition::default();
        let mut field = Field::default();
        let target = Arc::downgrade(&field.session);
        ime.begin(target.clone(), 2..2, 2);
        field.line.insert(None, "東京", Some(2..2));
        field.hold(&ime);
        assert!(field.line.mark().is_none());
        assert_eq!(field.line.text(), "東京");
        // The save failed before the input method committed.
        field.saving = false;
        assert_eq!(ime.finish(Some(target.clone())), ResultKind::Stale);
        // The next composition is ordinary again.
        assert_eq!(ime.begin(target, 1..1, 1), Some(true));
    }

    #[test]
    fn a_composition_over_a_pending_name_never_reaches_the_next_target() {
        let ime = Composition::default();
        let mut field = Field::default();
        assert!(!field.refuses_preedit(&ime));
        assert!(!ime.pending());
        field.hold(&ime);
        assert!(field.refuses_preedit(&ime) && field.refuses_preedit(&ime));
        // The save closed the editor and the page has the focus.
        let page = Arc::new(());
        assert_eq!(ime.finish(Some(Arc::downgrade(&page))), ResultKind::Stale);
        assert_eq!(ime.finish(Some(Arc::downgrade(&page))), ResultKind::Plain);
    }

    #[test]
    fn other_editors_still_take_and_clear_marked_text() {
        let mut field = Field::default();
        assert!(!field.commit(None, ""));
        field.line.insert(None, "か", Some(1..1));
        assert!(field.commit(None, "蚊"));
        assert_eq!(field.line.text(), "蚊");
        field.line.insert(None, "か", Some(1..1));
        assert!(field.commit(None, ""));
        assert_eq!(field.line.text(), "蚊");
    }

    #[test]
    fn an_address_replaces_only_the_tab_its_editor_opened_over() {
        let mut field = Field::default();
        // Without a tab the address already opens a new one.
        assert!(field.over(""));
        field.tab = "a".into();
        assert!(field.over("a"));
        // A peer closed it. The selection moved to the other pane, to a
        // recovered copy or nowhere.
        assert!(!field.over("b"));
        assert!(!field.over("local-1"));
        assert!(!field.over(""));
        // A cleared editor never claims the tab on screen.
        assert!(!Field::default().over("a"));
    }
}
