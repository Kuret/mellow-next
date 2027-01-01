//! Translate shell input for a private GTK seat. Mellow's keys carry both
//! a virtual key and the composed text. The private keymap is fixed, so an
//! unrepresentable character must use the view's text input path instead.
use super::{Control, Input, WebAction};
use anyhow::{Result, ensure};
use mellow_surface::{Button, ProfileCommand, ViewId};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{self, Receiver, SyncSender},
};

type Batch = (Vec<(ViewId, Input)>, Option<SyncSender<()>>, Option<ViewId>);

#[derive(Copy, Clone, PartialEq, Eq)]
enum NativeSource {
    Pointer,
    Keyboard,
}

#[derive(Default)]
pub(super) struct Seat {
    sizes: BTreeMap<ViewId, f64>,
    events: Vec<(ViewId, Input)>,
    unflushed: bool,
    flushed: Option<SyncSender<()>>,
    focus: Option<ViewId>,
    pending: BTreeMap<ViewId, NativeSource>,
    needs_click: BTreeSet<ViewId>,
    edit: Option<(ViewId, bool, SyncSender<bool>)>,
}

fn evdev(code: u16) -> Option<u32> {
    Some(match code {
        8 => 14,
        9 => 15,
        13 => 28,
        27 => 1,
        32 => 57,
        33 => 104,
        34 => 109,
        35 => 107,
        36 => 102,
        37 => 105,
        38 => 103,
        39 => 106,
        40 => 108,
        45 => 110,
        46 => 111,
        48 => 11,
        49..=57 => u32::from(code - 47),
        65..=90 => [
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
            17, 45, 21, 44,
        ][(code - 65) as usize],
        112..=121 => u32::from(code - 53),
        122 => 87,
        123 => 88,
        186 => 39,
        187 => 13,
        188 => 51,
        189 => 12,
        190 => 52,
        191 => 53,
        192 => 41,
        219 => 26,
        220 => 43,
        221 => 27,
        222 => 40,
        _ => return None,
    })
}

fn key(code: u16, modifiers: u32, text: &str) -> Option<(u32, u32)> {
    let key = evdev(code)?;
    if text.is_empty() || text == "\r" || text == "\t" {
        return Some((key, modifiers));
    }
    let bytes = text.as_bytes();
    if bytes.len() != 1 {
        return None;
    }
    const ROWS: &[(u32, &[u8], &[u8])] = &[
        (2, b"1234567890-=", b"!@#$%^&*()_+"),
        (16, b"qwertyuiop[]", b"QWERTYUIOP{}"),
        (30, b"asdfghjkl;'\x60", b"ASDFGHJKL:\"\x7e"),
        (43, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
        (57, b" ", b" "),
    ];
    for &(first, plain, shift) in ROWS {
        let Some(n) = key
            .checked_sub(first)
            .map(|k| k as usize)
            .filter(|n| *n < plain.len())
        else {
            continue;
        };
        let shifted = match bytes[0] {
            b if b == plain[n] && b == shift[n] => modifiers & 2,
            b if b == plain[n] => 0,
            b if b == shift[n] => 2,
            _ => return None,
        };
        return Some((key, (modifiers & !2) | shifted));
    }
    None
}

impl Seat {
    pub(super) fn take(&mut self) -> Batch {
        (
            std::mem::take(&mut self.events),
            self.flushed.take(),
            self.focus,
        )
    }

    // WebKit's UI process has independent keyboard and mouse queues.
    // Drain the preceding queue before a change of source could move
    // focus, while the key itself is still on this side of the pipe.
    pub(super) fn before_native(&mut self, message: &ProfileCommand) -> Option<ProfileCommand> {
        let ProfileCommand::Send { id, command } = message else {
            return None;
        };
        let previous = *self.pending.get(id)?;
        let next = match command {
            Control::Input(Input::Key(_, true)) => NativeSource::Keyboard,
            Control::Web(WebAction::Key {
                code,
                modifiers,
                text,
                down: true,
            }) if key(*code, *modifiers, text).is_some() => NativeSource::Keyboard,
            Control::Input(Input::Button(_, true))
            | Control::Web(WebAction::Click { down: true, .. }) => NativeSource::Pointer,
            _ => return None,
        };
        if previous == next {
            return None;
        }
        // If the request times out, the old field still has focus. Arm
        // this before waiting. Only a delivered primary press releases it.
        if matches!(
            command,
            Control::Input(Input::Button(0x110, true))
                | Control::Web(WebAction::Click {
                    button: Button::Left,
                    down: true,
                    ..
                })
        ) {
            self.needs_click.insert(*id);
        }
        Some(ProfileCommand::SettleInput(*id))
    }

    // Keyboard and pointer activity goes through Wayland, while GTK
    // executes edit commands from a separate pipe. A click that focuses
    // a field must precede text intended for it, even when the previous
    // batch is already in transit to the compositor.
    pub(super) fn before_control(&mut self, command: &ProfileCommand) -> Option<Receiver<()>> {
        if !self.unflushed
            || !matches!(
                command,
                ProfileCommand::Send {
                    command: Control::Web(_),
                    ..
                } | ProfileCommand::SettleInput(_)
            )
        {
            return None;
        }
        let (send, receive) = mpsc::sync_channel(1);
        self.flushed = Some(send);
        self.unflushed = false;
        Some(receive)
    }

    // Do not let a later native click change the target of an edit already
    // sent to GTK. The pipe has only one writer and one outstanding edit.
    pub(super) fn wait_for_edit(&mut self, message: &ProfileCommand) -> Option<Receiver<bool>> {
        let (id, blur) = match message {
            ProfileCommand::Send {
                id,
                command: Control::Web(command),
            } if command.edits_selection() => (*id, matches!(command, WebAction::Focus(false))),
            ProfileCommand::SettleInput(id) => (*id, false),
            _ => return None,
        };
        let (send, receive) = mpsc::sync_channel(1);
        self.edit = Some((id, blur, send));
        Some(receive)
    }

    pub(super) fn handled(&mut self, id: ViewId, ready: bool) -> Result<()> {
        let Some((expected, blur, ack)) = self.edit.take() else {
            anyhow::bail!("Unexpected edit receipt.");
        };
        ensure!(id == expected, "Unexpected edit target.");
        // Losing Wayland focus makes GTK finalize the current preedit.
        // Wait until the helper has resolved it according to the host's
        // command before telling the display to move the keyboard.
        if blur && self.focus == Some(id) {
            self.focus = None;
        }
        if ready && !blur {
            self.pending.remove(&id);
        }
        let _ = ack.try_send(ready);
        Ok(())
    }

    fn push(&mut self, id: ViewId, event: Input) -> Result<()> {
        match event {
            Input::Button(0x110, true) => {
                self.needs_click.remove(&id);
                self.pending.insert(id, NativeSource::Pointer);
            }
            Input::Key(_, true) => {
                self.pending.insert(id, NativeSource::Keyboard);
            }
            _ => {}
        }
        self.unflushed = true;
        if let Some((view, prior @ Input::Motion(..))) = self.events.last_mut()
            && *view == id
            && matches!(event, Input::Motion(..))
        {
            *prior = event;
            return Ok(());
        }
        ensure!(
            self.events.len() < 1024,
            "The engine stopped accepting input."
        );
        self.events.push((id, event));
        Ok(())
    }

    fn with_modifiers(&mut self, id: ViewId, flags: u32, down: bool, event: Input) -> Result<()> {
        // Key releases need not include the same flags as their press.
        // Release all four modifiers at the end of the gesture. The
        // compositor suppresses unmatched releases as well as duplicate downs.
        if !down {
            self.push(id, event)?;
        }
        for (mask, code) in [(2, 42), (4, 29), (8, 56), (128, 125)] {
            if !down || flags & mask != 0 {
                self.push(id, Input::Key(code, down))?;
            }
        }
        if down {
            self.push(id, event)?;
        }
        Ok(())
    }

    /// True if this seat consumed the command. Resize and focus still
    /// update WebKit's own widget state through the GTK control channel.
    pub(super) fn route(&mut self, message: &mut ProfileCommand) -> Result<bool> {
        let (id, command) = match message {
            ProfileCommand::Open { id, size, .. } => {
                self.focus = Some(*id);
                self.sizes.insert(*id, f64::from(size.factor()));
                return Ok(false);
            }
            ProfileCommand::Send { id, command } => (*id, command),
            // WP4 routes rule updates outside the native input seat.
            ProfileCommand::Rules(_)
            | ProfileCommand::RulesFor { .. }
            | ProfileCommand::DropSpace(_) => return Ok(false),
            ProfileCommand::Prepare(_)
            | ProfileCommand::SettleInput(_)
            | ProfileCommand::ColorScheme(_)
            | ProfileCommand::Shutdown => return Ok(false),
        };
        let Some(&scale) = self.sizes.get(&id) else {
            return Ok(false);
        };
        if self.needs_click.contains(&id) {
            match command {
                Control::Input(Input::Key(_, true))
                | Control::Web(WebAction::Key { down: true, .. }) => return Ok(true),
                Control::Web(WebAction::Focus(false) | WebAction::CancelComposition) => {}
                Control::Web(action) if action.edits_selection() => return Ok(true),
                _ => {}
            }
        }
        match command {
            Control::Close => {
                if self.focus == Some(id) {
                    self.focus = None;
                }
                self.sizes.remove(&id);
                self.pending.remove(&id);
                self.needs_click.remove(&id);
                self.events.retain(|(view, _)| *view != id);
                return Ok(false);
            }
            Control::Input(Input::Resize(size)) => {
                self.sizes.insert(id, f64::from(size.factor()));
                return Ok(false);
            }
            Control::Input(Input::Motion(x, y)) => {
                self.push(id, Input::Motion(*x * scale, *y * scale))?
            }
            Control::Input(Input::Scroll(x, y)) => {
                self.push(id, Input::Scroll(*x * scale, *y * scale))?
            }
            Control::Input(event) => self.push(id, *event)?,
            Control::Web(WebAction::Focus(true)) => {
                self.focus = Some(id);
                self.unflushed = true;
                return Ok(false);
            }
            Control::Web(WebAction::Leave) => self.push(id, Input::Motion(-20., -20.))?,
            Control::Web(WebAction::Click {
                button,
                down,
                modifiers,
                ..
            }) => {
                if *down {
                    self.focus = Some(id);
                }
                let code = match button {
                    Button::Left => 0x110,
                    Button::Right => 0x111,
                    Button::Middle => 0x112,
                };
                self.with_modifiers(id, *modifiers, *down, Input::Button(code, *down))?;
            }
            Control::Web(WebAction::Key {
                code,
                modifiers,
                text,
                down,
            }) => {
                if let Some((code, modifiers)) =
                    key(*code, *modifiers, if *down { text } else { "" })
                {
                    self.with_modifiers(id, modifiers, *down, Input::Key(code, *down))?;
                } else if *down && !text.is_empty() && !text.chars().any(char::is_control) {
                    *command = Control::Web(WebAction::Text(std::mem::take(text)));
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::Size;

    #[test]
    fn plain_text_and_non_us_keys_never_turn_into_navigation() {
        for (vk, text, linux, flags) in [
            (53, "%", 6, 2),
            (65, "A", 30, 2),
            (90, "z", 44, 0),
            (187, "+", 13, 2),
            (220, "|", 43, 2),
            (38, "", 103, 0),
        ] {
            assert_eq!(key(vk, 0, text), Some((linux, flags)));
        }
        for (vk, text) in [
            (53, "€"),
            (69, "é"),
            (65, "界"),
            (0, "?"),
            (81, "a"),
            (66, "áa"),
        ] {
            assert!(key(vk, 0, text).is_none());
        }
    }

    #[test]
    fn text_waits_for_a_preceding_native_click_once() -> Result<()> {
        let id = ViewId::MIN;
        let command = ProfileCommand::Send {
            id,
            command: Control::Web(WebAction::Text("É".into())),
        };
        let mut seat = Seat::default();
        assert!(seat.before_control(&command).is_none());
        seat.push(id, Input::Button(0x110, true))?;
        assert_eq!(seat.take().0.len(), 1);
        let done = seat.before_control(&command).unwrap();
        assert!(done.try_recv().is_err());
        seat.take().1.unwrap().try_send(())?;
        done.try_recv()?;
        assert!(seat.before_control(&command).is_none());
        Ok(())
    }

    #[test]
    fn keys_wait_for_their_own_click_until_delivery_is_confirmed() -> Result<()> {
        let id = ViewId::MIN;
        let key = |id, down| ProfileCommand::Send {
            id,
            command: Control::Web(WebAction::Key {
                code: 65,
                modifiers: 0,
                text: "a".into(),
                down,
            }),
        };
        let mut seat = Seat::default();
        assert!(seat.before_native(&key(id, true)).is_none());
        seat.push(id, Input::Button(0x110, true))?;
        seat.push(id, Input::Button(0x110, false))?;
        assert!(
            seat.before_native(&key(ViewId::new(2).unwrap(), true))
                .is_none()
        );
        assert!(seat.before_native(&key(id, false)).is_none());
        for ready in [false, true] {
            let check = seat.before_native(&key(id, true)).unwrap();
            assert_eq!(check, ProfileCommand::SettleInput(id));
            let done = seat.wait_for_edit(&check).unwrap();
            seat.handled(id, ready)?;
            assert_eq!(done.try_recv()?, ready);
        }
        assert!(seat.before_native(&key(id, true)).is_none());
        Ok(())
    }

    #[test]
    fn a_missed_click_does_not_redirect_typing_to_the_old_selection() -> Result<()> {
        let id = ViewId::MIN;
        let mut seat = Seat::default();
        let other = ViewId::new(2).unwrap();
        for view in [id, other] {
            seat.sizes.insert(view, 1.);
        }
        seat.push(id, Input::Key(30, true))?;
        let mut click = ProfileCommand::Send {
            id,
            command: Control::Input(Input::Button(0x110, true)),
        };
        let paste = |id| ProfileCommand::Send {
            id,
            command: Control::Web(WebAction::Paste("draft".into())),
        };
        let check = seat.before_native(&click).unwrap();
        let done = seat.wait_for_edit(&check).unwrap();
        seat.handled(id, false)?;
        assert!(!done.try_recv()?);
        assert!(seat.route(&mut paste(id))?);
        assert!(!seat.route(&mut paste(other))?);
        assert!(!seat.route(&mut ProfileCommand::Send {
            id,
            command: Control::Web(WebAction::Focus(false)),
        })?);
        assert!(seat.route(&mut paste(id))?);
        let check = seat.before_native(&click).unwrap();
        let done = seat.wait_for_edit(&check).unwrap();
        seat.handled(id, true)?;
        assert!(done.try_recv()?);
        assert!(seat.route(&mut click)?);
        assert!(!seat.route(&mut paste(id))?);
        Ok(())
    }

    #[test]
    fn finishing_a_preedit_precedes_wayland_focus_loss() -> Result<()> {
        let id = ViewId::MIN;
        let mut seat = Seat::default();
        seat.route(&mut ProfileCommand::Open {
            space: None,
            id,
            size: Size::new(720, 460),
            url: "https://example.test/".into(),
            shield: true,
            filtering: None,
            linked: false,
        })?;
        let mut blur = ProfileCommand::Send {
            id,
            command: Control::Web(WebAction::Focus(false)),
        };
        assert!(!seat.route(&mut blur)?);
        let done = seat.wait_for_edit(&blur).unwrap();
        assert_eq!(seat.take().2, Some(id));
        seat.handled(id, true)?;
        done.try_recv()?;
        assert_eq!(seat.take().2, None);
        Ok(())
    }

    #[test]
    fn only_the_intended_view_can_finish_an_edit() -> Result<()> {
        let mut seat = Seat::default();
        let id = ViewId::MIN;
        let command = ProfileCommand::Send {
            id,
            command: Control::Web(WebAction::Paste("雪".into())),
        };
        let done = seat.wait_for_edit(&command).unwrap();
        assert!(seat.handled(ViewId::new(2).unwrap(), true).is_err());
        assert!(done.try_recv().is_err());
        let done = seat.wait_for_edit(&command).unwrap();
        seat.handled(id, true)?;
        done.try_recv()?;
        assert!(seat.handled(id, true).is_err());
        Ok(())
    }

    #[test]
    fn scroll_scales_with_the_target_not_the_active_view() -> Result<()> {
        let mut seat = Seat::default();
        for (key, factor) in [(1, 1.), (2, 1.5)] {
            let id = ViewId::new(key).unwrap();
            assert!(!seat.route(&mut ProfileCommand::Open {
                space: None,
                id,
                url: "https://site.test".into(),
                size: Size::new(700, 400).scaled(factor),
                shield: true,
                filtering: None,
                linked: false,
            })?);
        }
        for n in [2, 1] {
            let id = ViewId::new(n).unwrap();
            for action in [
                Input::Motion(1., 1.),
                Input::Motion(2., 2.),
                Input::Scroll(4., -10.),
            ] {
                assert!(seat.route(&mut ProfileCommand::Send {
                    id,
                    command: Control::Input(action)
                })?);
            }
        }
        let first = ViewId::MIN;
        let second = ViewId::new(2).unwrap();
        assert_eq!(
            seat.take().0,
            [
                (second, Input::Motion(3., 3.)),
                (second, Input::Scroll(6., -15.)),
                (first, Input::Motion(2., 2.)),
                (first, Input::Scroll(4., -10.))
            ]
        );
        Ok(())
    }
}
