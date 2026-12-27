use super::*;
pub(super) fn flags(m: Modifiers) -> u32 {
    (if m.shift { 2 } else { 0 })
        | (if m.control { 4 } else { 0 })
        | (if m.alt { 8 } else { 0 })
        | (if m.platform { 128 } else { 0 })
}
pub(super) fn shortcut(m: Modifiers, mac: bool) -> bool {
    !m.alt && (m.control || mac && m.platform)
}

fn system_key(k: &Keystroke, windows: bool) -> bool {
    (windows && k.modifiers.platform) || k.modifiers.alt && matches!(k.key.as_str(), "f4" | "space")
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

fn key(k: &Keystroke, down: bool) -> Option<Web> {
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

impl Browser {
    pub(super) fn tools_clipboard_blocked(&mut self) -> bool {
        if self.page().is_some_and(Page::tools_focused) {
            self.tell("Clipboard shortcuts aren’t available in Gecko’s Developer Tools.");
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
    pub(super) fn keydown(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        if self.core.is_protected() && !self.core.protected_input() {
            self.close_protected(w, cx);
            cx.stop_propagation();
            return;
        }
        if cfg!(target_os = "windows")
            && let Some(page) = self.page_mut()
        {
            page.char_key = None;
        }
        let k = &e.keystroke;
        if system_key(k, cfg!(target_os = "windows")) || e.prefer_character_input {
            // Let the platform's text services handle dead keys and AltGr.
            return;
        }
        let cmd = shortcut(k.modifiers, cfg!(target_os = "macos"));
        let shift = k.modifiers.shift;
        let keyname = k.key.as_str();
        if cmd && keyname == "q" {
            w.remove_window();
            return;
        }
        if self.gate.is_some() {
            self.gate_key(keyname, cmd, w, cx);
            return;
        }
        if cmd && shift && keyname == "l" && self.core.is_isolated() && self.preview.is_none() {
            self.run(
                if self.core.is_protected() {
                    Op::Lock
                } else {
                    Op::ReturnToSpaces
                },
                w,
                cx,
            );
            return;
        }
        if keyname == "f11" {
            self.run(Op::Fullscreen, w, cx);
            return;
        }
        if self.transfer.is_some() {
            if !e.is_held || !matches!(keyname, "enter" | "space" | "p") {
                self.transfer_key(keyname, cmd, cx);
            }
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
            if self.editing.is_some() || self.menu.is_some() {
                if matches!(self.editing, Some(Sheet::Find)) {
                    self.web(Web::Find {
                        text: String::new(),
                        forward: true,
                        next: false,
                    });
                }
                self.dismiss();
            } else if let Some(page) = self.page_mut().filter(|p| p.switching().is_some()) {
                page.cancel_switch(cx);
            } else if let Some(resize) = self.resize.take() {
                if matches!(resize, Resize::Scrollbar(_)) {
                    self.tab_list.end_drag();
                }
                self.layout = self.core.layout(self.active.clone());
                self.prefs.sidebar_width = self.core.preferences().sidebar_width;
            } else if self.page().is_some_and(|p| p.panel != BlockerPanel::Closed) {
                self.web(Web::Blocker(BlockerPanel::Closed));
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
            if matches!(keyname, "down" | "up" | "tab" | "enter") && !entries.is_empty() {
                let n = entries.len();
                if keyname == "enter" {
                    if e.is_held
                        && matches!(
                            panel,
                            Panel::Media(_) | Panel::Keep(_) | Panel::Destination(_)
                        )
                    {
                        cx.stop_propagation();
                        return;
                    }
                    self.run(entries[self.pointer.min(n - 1)].op.clone(), w, cx);
                    return;
                }
                let delta = if keyname == "up" || keyname == "tab" && shift {
                    n - 1
                } else {
                    1
                };
                self.pointer = (self.pointer + delta) % n;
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
                    if self.page().is_some_and(|p| p.panel != BlockerPanel::Closed) {
                        Some(Op::Web(Web::Blocker(BlockerPanel::Closed)))
                    } else {
                        Some(Op::Close(self.active.clone()))
                    }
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
                "enter" => {
                    let op = if matches!(sheet, Sheet::Find) {
                        Op::FindNext(!shift)
                    } else {
                        self.choices()
                            .get(self.pointer)
                            .map(|e| e.op.clone())
                            .unwrap_or(Op::Submit)
                    };
                    self.run(op, w, cx);
                }
                "down" | "up" | "tab" => {
                    let n = self.choices().len().max(1);
                    let back = keyname == "up" || keyname == "tab" && shift;
                    self.pointer = (self.pointer + if back { n - 1 } else { 1 }) % n;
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
    pub(super) fn keyup(&mut self, e: &KeyUpEvent, _: &mut Window, _: &mut Cx) {
        if self.switcher.is_none()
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
            self.web(evt);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Keystroke, Modifiers, Web, key, shortcut, system_key};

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
