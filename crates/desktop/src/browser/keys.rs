use super::*;

#[cfg(any(test, all(target_os = "macos", feature = "mac-webkit-tabs")))]
pub(super) const NATIVE_SHORTCUTS: &[&str] = &[
    "cmd-t",
    "cmd-shift-t",
    "cmd-l",
    "cmd-k",
    "cmd-r",
    "cmd-shift-r",
    "cmd-w",
    "cmd-q",
    "cmd-f",
    "cmd-e",
    "cmd-b",
    "cmd-h",
    "cmd-shift-h",
    "cmd-j",
    "cmd-n",
    "cmd-shift-n",
    "cmd-shift-l",
    "cmd-shift-s",
    "cmd-,",
    "cmd-=",
    "cmd--",
    "cmd-0",
    "cmd-shift-[",
    "cmd-shift-]",
];

pub(super) fn flags(m: Modifiers) -> u32 {
    (if m.shift { 2 } else { 0 })
        | (if m.control { 4 } else { 0 })
        | (if m.alt { 8 } else { 0 })
        | (if m.platform { 128 } else { 0 })
}
pub(super) fn shortcut(m: Modifiers, mac: bool) -> bool {
    !m.alt && (m.control || mac && m.platform)
}

fn quick_access_key(k: &Keystroke) -> bool {
    k.key == "space" && k.modifiers.shift && shortcut(k.modifiers, cfg!(target_os = "macos"))
}

fn system_key(k: &Keystroke, windows: bool) -> bool {
    (windows && k.modifiers.platform) || k.modifiers.alt && matches!(k.key.as_str(), "f4" | "space")
}

// Shift+F10 and the Menu key ask for the menu of the current item, as a
// right click does with the pointer.
fn menu_key(k: &Keystroke) -> bool {
    let m = k.modifiers;
    !m.control && !m.alt && !m.platform && (k.key == "menu" || k.key == "f10" && m.shift)
}

/// Enter and Space presses that a focused caption button took as its click.
/// GPUI clicks on the release, so the page must see neither half.
#[derive(Default)]
pub(super) struct CaptionKeys(u8);

impl CaptionKeys {
    fn bit(k: &Keystroke) -> u8 {
        match k.key.as_str() {
            "enter" => 1,
            "space" => 2,
            _ => 0,
        }
    }
    /// A caption has focus. It takes the presses GPUI clicks with.
    pub(super) fn press(&mut self, k: &Keystroke) -> bool {
        let bit = if k.modifiers.modified() {
            0
        } else {
            Self::bit(k)
        };
        self.0 |= bit;
        bit != 0
    }
    /// The press reached the window, so its release goes there as well.
    pub(super) fn pass(&mut self, k: &Keystroke) {
        self.0 &= !Self::bit(k);
    }
    /// Whether this release ends a press that a caption took.
    pub(super) fn release(&mut self, k: &Keystroke) -> bool {
        let taken = self.0 & Self::bit(k) != 0;
        self.pass(k);
        taken
    }
}

// GPUI may fold Shift into a punctuation name. The ASCII value of '%'
// happens to be VK_LEFT. CEF needs the key position plus the Shift flag.
fn shifted_digit(key: &str) -> Option<u16> {
    if key.len() != 1 {
        return None;
    }
    ")!@#$%^&*("
        .find(key)
        .map(|digit| b'0' as u16 + digit as u16)
}

// On Windows GPUI delivers printable key metadata before WM_CHAR carries
// the composed text. Dispatch one key event with both pieces. An empty
// keydown followed by text would type two spaces in Gecko.
pub(super) fn commit_char(pending: &mut Option<(u16, u32)>, text: &str) -> Web {
    if let Some((code, modifiers)) = pending.take()
        && code != 0
        && text.chars().count() == 1
        && !text.chars().any(char::is_control)
    {
        Web::Key {
            code,
            modifiers,
            text: text.into(),
            down: true,
        }
    } else {
        Web::Text(text.into())
    }
}

pub(super) fn key(k: &Keystroke, down: bool) -> Option<Web> {
    let mut text = String::new();
    let mut modifiers = flags(k.modifiers);
    let code = match k.key.as_str() {
        "backspace" => 8,
        "tab" => 9,
        "enter" | "return" => {
            text = "\r".into();
            13
        }
        "escape" => 27,
        "space" => {
            text = " ".into();
            32
        }
        "pageup" | "page-up" => 33,
        "pagedown" | "page-down" => 34,
        "end" => 35,
        "home" => 36,
        "left" => 37,
        "up" => 38,
        "right" => 39,
        "down" => 40,
        "insert" => 45,
        "delete" => 46,
        ";" | ":" => 186,
        "=" | "+" => 187,
        "," | "<" => 188,
        "-" | "_" => 189,
        "." | ">" => 190,
        "/" | "?" => 191,
        "\u{60}" | "~" => 192,
        "[" | "{" => 219,
        "\\" | "|" => 220,
        "]" | "}" => 221,
        "'" | "\"" => 222,
        v if shifted_digit(v).is_some() => {
            modifiers |= 2;
            shifted_digit(v)?
        }
        v if v.len() == 1 && v.as_bytes()[0].is_ascii_alphanumeric() => {
            v.as_bytes()[0].to_ascii_uppercase() as u16
        }
        v if v.starts_with('f') => {
            111 + v[1..]
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=12).contains(n))?
        }
        _ if k.key_char.is_some() => 0,
        _ => return None,
    };
    if k.modifiers.control || k.modifiers.platform {
        text.clear();
    } else if let Some(c) = k
        .key_char
        .as_ref()
        .filter(|s| !s.chars().any(|c| c.is_control()))
    {
        text = c.clone();
    }
    Some(Web::Key {
        code,
        modifiers,
        text,
        down,
    })
}

// Arrow keys wrap, page keys stop at the boundary. Home and End
// belong to the text field when Finder is active.
fn choice_index(
    key: &str,
    shift: bool,
    index: usize,
    count: usize,
    page: usize,
    menu: bool,
) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let index = index.min(last);
    let backwards = key == "up" || key == "tab" && shift;
    match key {
        "up" | "down" | "tab" => Some(if backwards {
            index.checked_sub(1).unwrap_or(last)
        } else {
            (index + 1) % count
        }),
        "home" if menu => Some(0),
        "end" if menu => Some(last),
        "pageup" | "page-up" => Some(index.saturating_sub(page.max(1))),
        "pagedown" | "page-down" => Some(index.saturating_add(page.max(1)).min(last)),
        _ => None,
    }
}

impl Browser {
    fn move_choice(&mut self, key: &str, shift: bool, entries: &[Entry], menu: bool) -> bool {
        let row_height = if menu { 32. } else { 48. };
        let page = (f32::from(self.choice_scroll.bounds().size.height) / row_height) as usize;
        let next = |index| {
            let page = page.saturating_sub(1);
            choice_index(key, shift, index, entries.len(), page, menu)
        };
        let choice = if menu {
            &mut self.pointer
        } else {
            &mut self.choice
        };
        let Some(index) = choice.step(entries, next) else {
            return false;
        };
        // The menu's header and separators are separate scroll children.
        let before = if menu {
            1 + entries[..=index].iter().filter(|entry| entry.line).count()
        } else {
            0
        };
        if index == 0 {
            self.choice_scroll.set_offset(Point::default());
        }
        self.choice_scroll.scroll_to_item(before + index);
        true
    }
    pub(super) fn tools_clipboard_blocked(&mut self) -> bool {
        if self.page().is_some_and(Page::tools_focused) {
            self.tell("Clipboard shortcuts aren’t available in the docked Developer Tools.");
            return true;
        }
        false
    }
    fn clipboard(&mut self, cut: bool, cx: &mut Cx) {
        if self.tools_clipboard_blocked() {
            return;
        }
        if let Some(p) = self.page_mut() {
            if !p.selection.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(p.selection.clone()));
            }
            p.action(Web::Edit(if cut { WebEdit::Cut } else { WebEdit::Copy }));
        }
    }
    fn cycle(&mut self, reverse: bool, cx: &mut Cx) {
        let rows: Vec<_> = self
            .sidebar
            .essentials
            .iter()
            .chain(&self.sidebar.rows)
            .filter(|r| !r.folder)
            .collect();
        if rows.is_empty() {
            return;
        }
        let n = rows.len();
        let k = rows.iter().position(|row| row.id == self.active);
        let i = if reverse {
            (k.unwrap_or(0) + n - 1) % n
        } else {
            (k.unwrap_or(n - 1) + 1) % n
        };
        self.select(rows[i].id.clone(), cx);
    }
    /// The keyboard opens the active tab's menu only while that tab and its
    /// page are what the keys go to. In every other state the key keeps its
    /// old meaning, which for a page is its own context menu.
    fn tab_menu_ready(&self) -> bool {
        self.page_input_allowed()
            && self.typing.is_none()
            && self.preview.is_none()
            && self.linked.is_none()
            && !self.full
            && self.resize.is_none()
            && self.mouse_page.is_none()
            && self.row(&self.active).is_some()
            && self
                .page()
                .is_none_or(|page| !page.tools_focused() && page.switching().is_none())
    }
    fn open_tab_menu(&mut self, w: &mut Window, cx: &mut Cx) {
        let id = self.active.clone();
        // Without a pointer the menu belongs beside the row it is about.
        let beside = (self.docked() || self.peek)
            .then(|| self.tab_list.anchor(&self.sidebar, &id))
            .flatten();
        self.tab_context(&id, w, cx);
        if let (Some((_, at)), Some(beside)) = (&mut self.menu, beside) {
            *at = beside;
        }
    }
    pub(super) fn keydown(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        self.caption_keys.pass(&e.keystroke);
        if self.core.is_protected() && !self.core.protected_input() {
            self.close_partition(cx);
            cx.stop_propagation();
            return;
        }
        if self.typing.is_some() && e.keystroke.key == "escape" {
            self.typing = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.accepts_typing(w) && !system_key(&e.keystroke, cfg!(target_os = "windows")) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.closing.is_some() {
            self.close_key(e, w, cx);
            return;
        }
        if self.blocker.migration.is_some() {
            self.migration_key(e, w, cx);
            return;
        }
        if cfg!(target_os = "windows")
            && let Some(page) = self.page_mut()
        {
            page.char_key = None;
        }
        if let Some(scene) = &mut self.linked {
            scene.char_key = None;
        }
        let k = &e.keystroke;
        if system_key(k, cfg!(target_os = "windows")) || e.prefer_character_input {
            // Let the platform's text services handle dead keys and AltGr.
            return;
        }
        if self.composing_key(e, w) {
            return;
        }
        let cmd = shortcut(k.modifiers, cfg!(target_os = "macos"));
        let shift = k.modifiers.shift;
        let keyname = k.key.as_str();
        // A system-wide Quick Access shortcut must never reach the page
        // when no password manager has registered to handle it.
        if self.typing.is_some() && quick_access_key(k) {
            cx.stop_propagation();
            return;
        }
        if cmd && keyname == "q" {
            cx.stop_propagation();
            if !e.is_held {
                self.request_close(w, cx);
            }
            return;
        }
        if self.gate.is_some() {
            if e.is_held && (keyname == "enter" || (cmd && keyname == "s")) {
                cx.stop_propagation();
                return;
            }
            self.gate_key(keyname, cmd, w, cx);
            return;
        }
        if cmd && shift && keyname == "l" && self.core.is_isolated() && self.preview.is_none() {
            self.run(Op::Lock, w, cx);
            return;
        }
        if keyname == "f11" {
            self.run(Op::Fullscreen, w, cx);
            return;
        }
        if self.linked.is_some() && self.menu.is_none() {
            self.comparison_key(e, w, cx);
            return;
        }
        if self.transfer.is_some() {
            if !e.is_held || !matches!(keyname, "enter" | "space" | "p" | "a" | "o") {
                self.transfer_key(keyname, cmd, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.field.saving || (self.field.rename.is_some() && e.is_held && keyname == "enter") {
            cx.stop_propagation();
            return;
        }
        if self.importing {
            return;
        }
        if self.sidebar.locked {
            if keyname == "enter" {
                self.run(Op::Lock, w, cx);
            }
            return;
        }
        if self.switcher_key(k, cx) {
            cx.stop_propagation();
            return;
        }
        if self.rules.is_some() {
            self.rules_key(e, w, cx);
            return;
        }
        let tools = keyname == "f12"
            || keyname == "i"
                && (cmd && shift
                    || cfg!(target_os = "macos") && k.modifiers.platform && k.modifiers.alt);
        if tools
            && self.preview.is_none()
            && !self.core.is_protected()
            && self.page().is_some()
            && self.editing.is_none()
        {
            if !e.is_held {
                self.run(Op::Inspect(None), w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if keyname == "escape" && self.picker.is_some() {
            self.picker_key(e, w, cx);
            return;
        }
        if keyname == "escape" && self.question.is_some() {
            self.question_key(e, w, cx);
            return;
        }
        if keyname == "escape" {
            if cx.stop_active_drag(w) {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.editing.is_some() || self.menu.is_some() {
                if matches!(self.editing, Some(Sheet::Find)) {
                    self.web(Web::Find {
                        text: String::new(),
                        forward: true,
                        next: false,
                    });
                }
                self.dismiss();
            } else if self.selection.clear() {
                // Leave the active tab and its page focus alone.
            } else if let Some(page) = self.page_mut().filter(|p| p.switching().is_some()) {
                page.decline_switch(cx);
            } else if let Some(resize) = self.resize.take() {
                if matches!(resize, Resize::Scrollbar(_)) {
                    self.tab_list.end_drag();
                }
                self.layout = self.core.layout(self.active.clone());
                self.prefs.sidebar_width = self.core.preferences().sidebar_width;
            } else if self.exit_presentation() {
                // The next frame restores the previous window mode and grid.
            } else if self.preview.is_some() {
                self.run(Op::Close(preview::KEY.into()), w, cx);
            } else if self.peek {
                self.peek = false;
            } else if self.full {
                w.toggle_fullscreen();
            } else if self.page().is_some_and(|p| p.loading) {
                self.web(Web::Stop);
            } else if let Some(evt) = key(k, true) {
                self.web(evt);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some((panel, _)) = &self.menu {
            let entries = self.items(panel);
            if keyname == "enter" && !entries.is_empty() {
                #[cfg(target_os = "linux")]
                if e.is_held && matches!(panel, Panel::OptionalEngines(_)) {
                    cx.stop_propagation();
                    return;
                }
                if e.is_held
                    && matches!(
                        panel,
                        Panel::Media(_)
                            | Panel::Passwords(_)
                            | Panel::Logins(_)
                            | Panel::PasswordSettings(_)
                            | Panel::Keep(_)
                            | Panel::Destination(_)
                            | Panel::EngineChecks
                            | Panel::Updates
                            | Panel::NewList(..)
                            | Panel::ConfirmStopped(..)
                            | Panel::ConfirmUnfiltered(_)
                    )
                {
                    cx.stop_propagation();
                    return;
                }
                // A peer can move or close a tab while the menu is open. Run
                // the highlighted row, never the one that took its place.
                match self.pointer.find(&entries) {
                    Some(index) => self.run(entries[index].op.clone(), w, cx),
                    None => cx.stop_propagation(),
                }
                return;
            }
            if !cmd && self.move_choice(keyname, shift, &entries, true) {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if cmd {
            let op = match keyname {
                "enter" if self.preview.is_some() && self.editing.is_none() => self
                    .preview_address()
                    .map(|u| Op::Menu(Panel::Keep(u.to_owned())))
                    .or(Some(Op::Disabled)),
                "t" if shift => Some(Op::Reopen),
                "t" => Some(Op::Sheet(Sheet::New)),
                "l" | "k" => Some(Op::Sheet(Sheet::Go)),
                "r" => Some(Op::Web(Web::Reload { fresh: shift })),
                "b" => Some(Op::Compact),
                "p" if shift && self.editing.is_none() => {
                    if e.is_held {
                        cx.stop_propagation();
                        return;
                    }
                    self.password_menu().map(Op::Menu)
                }
                "m" if shift && self.editing.is_none() => self
                    .media_panel()
                    .map(|state| Op::Menu(Panel::Media(state))),
                "m" if k.modifiers.control
                    && !shift
                    && self.editing.is_none()
                    && !self.active.is_empty() =>
                {
                    Some(Op::Mute(
                        self.active.clone(),
                        !self.muted.contains(&self.active),
                    ))
                }
                "f" if !self.active.is_empty() => Some(Op::Sheet(Sheet::Find)),
                "h" if shift => Some(Op::Sheet(Sheet::History)),
                "h" => Some(Op::Menu(Panel::History)),
                "j" if !self.core.is_protected() => Some(Op::Menu(self.download_panel())),
                "e" if self.row(&self.active).is_some() => Some(Op::Menu(Panel::Engine(
                    Edit::TabEngine,
                    self.active.clone(),
                ))),
                "w" => {
                    if self.editing.is_some() || self.menu.is_some() {
                        self.dismiss();
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    Some(Op::Close(self.active.clone()))
                }
                "n" if shift => Some(Op::Sheet(Sheet::NewSpace)),
                "n" => Some(Op::Sheet(Sheet::NewFolder)),
                "s" if shift && self.row(&self.active).is_some() => {
                    Some(Op::Sheet(Sheet::Split(self.active.clone(), false)))
                }
                "s" => Some(Op::Compact),
                "," => Some(Op::Menu(Panel::Settings)),
                "+" | "=" => Some(Op::Zoom(10)),
                "-" => Some(Op::Zoom(-10)),
                "0" => Some(Op::ResetZoom),
                "[" | "]" | "{" | "}" if shift || matches!(keyname, "{" | "}") => {
                    if self.preview.is_none() {
                        self.cycle(matches!(keyname, "[" | "{"), cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "pageup" | "page-up" | "pagedown" | "page-down" if shift => {
                    self.step_space(matches!(keyname, "pageup" | "page-up"), w, cx);
                    cx.stop_propagation();
                    return;
                }
                "pageup" | "page-up" | "pagedown" | "page-down" if !shift => {
                    if self.preview.is_none() {
                        self.cycle(matches!(keyname, "pageup" | "page-up"), cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                    let index = (keyname.as_bytes()[0] - b'1') as usize;
                    let mut tabs = self
                        .sidebar
                        .essentials
                        .iter()
                        .chain(&self.sidebar.rows)
                        .filter(|r| !r.folder);
                    (if index == 8 {
                        tabs.next_back()
                    } else {
                        tabs.nth(index)
                    })
                    .map(|r| Op::Select(r.id.clone()))
                }
                _ => None,
            };
            if let Some(op) = op {
                self.run(op, w, cx);
                return;
            }
        }
        if self.picker.is_some() {
            self.picker_key(e, w, cx);
            return;
        }
        if self.question.is_some() {
            self.question_key(e, w, cx);
            return;
        }
        if let Some(sheet) = &self.editing {
            if self.field.line.mark().is_some() {
                return;
            }
            match keyname {
                // A held Enter must not open a visit from the page it turned to.
                "enter"
                    if e.is_held
                        && matches!(
                            sheet,
                            Sheet::History | Sheet::LoginInput(_) | Sheet::PasswordAccount(_)
                        ) => {}
                "enter" => {
                    let op = if matches!(sheet, Sheet::Find) {
                        Op::FindNext(!shift)
                    } else {
                        self.choice.op(&self.choices())
                    };
                    self.run(op, w, cx);
                }
                "down" | "up" | "tab" | "pageup" | "page-up" | "pagedown" | "page-down" => {
                    self.move_choice(keyname, shift, &self.choices(), false);
                    cx.notify();
                }
                _ => {
                    if !self.field_key(k, w, cx) {
                        return;
                    }
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.menu.is_some() {
            return;
        }
        if menu_key(k) && self.tab_menu_ready() {
            if !e.is_held {
                self.open_tab_menu(w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if k.modifiers.alt {
            match keyname {
                "left" => {
                    self.run(Op::Web(Web::Back), w, cx);
                    return;
                }
                "right" => {
                    self.run(Op::Web(Web::Forward), w, cx);
                    return;
                }
                "space" => return,
                _ => {}
            }
        }
        if self.active.is_empty() && self.cookie_key(e, w, cx) {
            return;
        }
        match keyname {
            "f5" => self.run(Op::Web(Web::Reload { fresh: shift }), w, cx),
            "f6" => self.run(Op::Sheet(Sheet::Go), w, cx),
            "f2" if self.row(&self.active).is_some() => {
                self.run(Op::Sheet(Sheet::Rename(self.active.clone())), w, cx)
            }
            "enter" if self.page().is_none() && !self.active.is_empty() => {
                self.select(self.active.clone(), cx)
            }
            "enter" if self.active.is_empty() => self.run(Op::Sheet(Sheet::New), w, cx),
            "v" if cmd => self.paste_page(cx),
            "c" | "x" if cmd => self.clipboard(keyname == "x", cx),
            "a" if cmd => self.web(Web::Edit(WebEdit::SelectAll)),
            "z" if cmd => self.web(Web::Edit(if shift { WebEdit::Redo } else { WebEdit::Undo })),
            "y" if cmd => self.web(Web::Edit(WebEdit::Redo)),
            _ if self.page().is_some() => {
                if let Some(event) = key(k, true) {
                    if cfg!(target_os = "windows")
                        && !cmd
                        && !k.modifiers.alt
                        && k.key_char.is_some()
                        && let Web::Key {
                            code, modifiers, ..
                        } = &event
                        && let Some(page) = self.page_mut()
                    {
                        page.char_key = Some((*code, *modifiers));
                        return;
                    }
                    self.web(event);
                } else {
                    return;
                }
            }
            _ if !cmd && !k.modifiers.alt && k.key_char.is_some() => {
                self.show_editor(Sheet::New, w, cx);
                self.field
                    .line
                    .insert(None, k.key_char.as_deref().unwrap_or_default(), None);
                self.changed(w, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn keyup(&mut self, e: &KeyUpEvent, w: &mut Window, _: &mut Cx) {
        if self.caption_keys.release(&e.keystroke) {
            return;
        }
        if self.accepts_typing(w)
            && !self.composition.pending()
            && (self.typing.is_none() || !quick_access_key(&e.keystroke))
            && self.closing.is_none()
            && self.blocker.migration.is_none()
            && self.switcher.is_none()
            && !system_key(&e.keystroke, cfg!(target_os = "windows"))
            && self.gate.is_none()
            && self.question.is_none()
            && self.picker.is_none()
            && self.editing.is_none()
            && self.menu.is_none()
            && self.transfer.is_none()
            && !self.sidebar.locked
            && !self.importing
            && let Some(evt) = key(&e.keystroke, false)
        {
            if let Some(scene) = self.linked.as_mut() {
                scene.keyboard(evt);
            } else {
                self.web(evt);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn a_caption_press_keeps_both_halves_from_the_page() {
        let key = |name: &'static str| gpui::Keystroke::parse(name).unwrap();
        let mut keys = super::CaptionKeys::default();
        assert!(keys.press(&key("enter")) && keys.press(&key("space")));
        // Shift added before the release cancels GPUI's click. The release
        // still belongs to the caption, once.
        assert!(keys.release(&key("shift-enter")) && keys.release(&key("space")));
        assert!(!keys.release(&key("enter")) && !keys.release(&key("space")));
        // Tab and accelerators keep going to the window.
        for name in ["tab", "a", "shift-enter", "ctrl-enter", "alt-space"] {
            assert!(!keys.press(&key(name)), "{name}");
            assert!(!keys.release(&key(name)), "{name}");
        }
        // A click moves focus to the window before its release can bubble.
        // The next press there gets its own release back.
        assert!(keys.press(&key("enter")));
        keys.pass(&key("enter"));
        assert!(!keys.release(&key("enter")));
    }
    #[test]
    fn native_browser_shortcuts_leave_standard_text_editing_with_appkit() {
        let keys = super::NATIVE_SHORTCUTS;
        let mut seen = std::collections::BTreeSet::new();
        for &key in keys {
            let press = gpui::Keystroke::parse(key).unwrap();
            assert!(press.modifiers.platform && !press.modifiers.alt);
            assert!(!matches!(
                press.key.as_str(),
                "a" | "x" | "c" | "v" | "z" | "y"
            ));
            assert!(seen.insert((press.key, press.modifiers.shift)));
        }
        for required in ["cmd-t", "cmd-l", "cmd-w", "cmd-q", "cmd-e", "cmd-shift-l"] {
            assert!(keys.contains(&required));
        }
    }

    use super::{Keystroke, Modifiers, Web, choice_index, key, menu_key, shortcut, system_key};

    #[test]
    fn only_shift_f10_and_the_menu_key_ask_for_the_tab_menu() {
        let press = |text: &'static str| menu_key(&Keystroke::parse(text).unwrap());
        assert!(press("shift-f10"));
        assert!(press("menu"));
        assert!(press("shift-menu"));
        for other in [
            "f10",
            "ctrl-shift-f10",
            "alt-shift-f10",
            "cmd-shift-f10",
            "ctrl-menu",
            "alt-menu",
            "shift-f9",
            "m",
        ] {
            assert!(!press(other), "{other}");
        }
    }

    #[test]
    fn keyboard_selection_wraps_one_row_at_a_time_and_keeps_finder_text_keys() {
        let step = |key, shift, index| choice_index(key, shift, index, 19, 6, true);
        assert_eq!(step("up", false, 0), Some(18));
        assert_eq!(step("tab", true, 0), Some(18));
        assert_eq!(step("down", false, 18), Some(0));
        assert_eq!(step("tab", false, 4), Some(5));
        assert_eq!(step("home", false, 12), Some(0));
        assert_eq!(step("end", false, 12), Some(18));
        assert_eq!(step("page-down", false, 9), Some(15));
        assert_eq!(step("pagedown", false, 17), Some(18));
        assert_eq!(step("pageup", false, 3), Some(0));
        assert_eq!(step("page-up", false, 40), Some(12));
        assert_eq!(choice_index("tab", false, 0, 0, 0, false), None);
        assert_eq!(choice_index("home", false, 1, 3, 4, false), None);
        assert_eq!(choice_index("end", false, 1, 3, 4, false), None);
    }

    #[test]
    fn shifted_digits_send_vk_digit_codes_with_their_actual_characters() {
        for (i, c) in ")!@#$%^&*(".chars().enumerate() {
            let press = Keystroke {
                key: c.to_string(),
                key_char: Some(c.to_string()),
                modifiers: Default::default(),
            };
            let Some(Web::Key {
                code,
                modifiers,
                text,
                ..
            }) = key(&press, true)
            else {
                panic!()
            };
            assert_eq!(code, 48 + i as u16);
            assert_eq!(modifiers & 2, 2);
            assert_eq!(text, c.to_string());
        }
    }

    #[test]
    fn windows_printable_keys_commit_once_with_the_composed_character() {
        for (code, modifiers, text) in [(32, 0, " "), (69, 0, "é"), (53, 2, "%")] {
            let mut pending = Some((code, modifiers));
            let Web::Key {
                code: vk,
                modifiers: flags,
                down: true,
                text: typed,
            } = super::commit_char(&mut pending, text)
            else {
                panic!()
            };
            assert_eq!((code, modifiers, text), (vk, flags, typed.as_str()));
            assert!(pending.is_none());
            assert!(matches!(super::commit_char(&mut pending, "あ"), Web::Text(t) if t == "あ"));
        }
        let mut pending = Some((65, 0));
        assert!(matches!(super::commit_char(&mut pending, "かな"), Web::Text(t) if t == "かな"));
        assert!(pending.is_none());
    }

    #[test]
    fn command_shortcuts_leave_altgr_and_windows_controls_alone() {
        let altgr = Modifiers {
            control: true,
            alt: true,
            ..Default::default()
        };
        let meta = Modifiers {
            platform: true,
            ..Default::default()
        };
        assert!(!shortcut(altgr, false));
        assert!(!shortcut(meta, false));
        assert!(shortcut(meta, true));
        assert!(shortcut(
            Modifiers {
                control: true,
                ..Default::default()
            },
            false
        ));
        assert!(system_key(
            &Keystroke {
                key: "f4".into(),
                key_char: None,
                modifiers: Modifiers {
                    alt: true,
                    ..Default::default()
                }
            },
            true
        ));
        assert!(system_key(
            &Keystroke {
                key: "left".into(),
                key_char: None,
                modifiers: meta
            },
            true
        ));
    }
}
