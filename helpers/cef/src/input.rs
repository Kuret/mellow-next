use cef::*;
use mellow_surface::Input;

#[derive(Default)]
pub(super) struct Seat {
    mouse: MouseEvent,
    shift: bool,
    /// A pane of a comparison moves exactly the distance that it is told.
    linked: bool,
    rest: [f64; 2],
}

/// How far CEF on Windows scrolls for a turn of the wheel, 120 to a notch: a third
/// of 100 pixels for each line that a notch has in the user's settings. It drops
/// what is less than a pixel.
fn moved(turn: i32, lines: u32) -> f64 {
    f64::from((turn as f32 / 120. * (lines as f32 * (100. / 3.))).trunc())
}

/// How far to turn for this many pixels. The next turn makes up for what this one
/// moves too far or not far enough.
fn turn(distance: f64, lines: u32, rest: &mut f64) -> i32 {
    // No scrolling at all, or a whole page at a time.
    if !(1..=100).contains(&lines) {
        return distance.round() as i32;
    }
    let wanted = distance + *rest;
    let pixels = wanted.abs().round();
    let mut turn = (pixels * 3.6 / f64::from(lines)) as i32;
    while moved(turn, lines) < pixels {
        turn += 1;
    }
    if moved(turn, lines) - pixels > pixels - moved(turn - 1, lines) {
        turn -= 1;
    }
    turn *= if wanted < 0. { -1 } else { 1 };
    *rest = wanted - moved(turn, lines);
    turn
}

/// The lines and characters for one notch in the user's settings.
#[cfg(windows)]
fn notch() -> [u32; 2] {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES, SystemParametersInfoW,
    };
    let read = |what, mut value: u32| {
        // SAFETY: Both settings are one u32. A failure leaves the default.
        unsafe { SystemParametersInfoW(what, 0, (&raw mut value).cast(), 0) };
        value
    };
    [
        read(SPI_GETWHEELSCROLLCHARS, 1),
        read(SPI_GETWHEELSCROLLLINES, 3),
    ]
}

/// Only Windows has such settings.
#[cfg(not(windows))]
fn notch() -> [u32; 2] {
    [1, 3]
}

impl Seat {
    pub fn new(linked: bool) -> Self {
        Self {
            linked,
            ..Self::default()
        }
    }

    /// The panes of a comparison all get the same distance. An ordinary tab
    /// keeps the speed that Chromium gives it.
    fn scroll(&mut self, x: f64, y: f64, host: &BrowserHost) {
        if cfg!(windows) && self.linked {
            let [chars, lines] = notch();
            let across = turn(-x, chars, &mut self.rest[0]);
            let down = turn(-y, lines, &mut self.rest[1]);
            // CEF on Windows forgets the second of two directions.
            if across != 0 {
                host.send_mouse_wheel_event(Some(&self.mouse), across, 0);
            }
            if down != 0 {
                host.send_mouse_wheel_event(Some(&self.mouse), 0, down);
            }
            return;
        }
        host.send_mouse_wheel_event(Some(&self.mouse), (-x).round() as i32, (-y).round() as i32);
    }

    pub fn apply(&mut self, input: Input, host: &BrowserHost) {
        match input {
            Input::Motion(x, y) => {
                self.mouse.x = x.round() as i32;
                self.mouse.y = y.round() as i32;
                host.send_mouse_move_event(Some(&self.mouse), 0);
            }
            Input::Button(0x110, down) => {
                self.mouse.modifiers = if down { 16 } else { 0 };
                host.set_focus(1);
                host.send_mouse_click_event(
                    Some(&self.mouse),
                    MouseButtonType::LEFT,
                    (!down) as i32,
                    1,
                );
            }
            Input::Scroll(x, y) => self.scroll(x, y, host),
            Input::Key(42, down) => self.shift = down,
            Input::Key(code, down) => {
                let Some((vk, char)) = decode(code, self.shift) else {
                    return;
                };
                let mut event = KeyEvent {
                    type_: if down {
                        KeyEventType::RAWKEYDOWN
                    } else {
                        KeyEventType::KEYUP
                    },
                    modifiers: if self.shift { 2 } else { 0 },
                    windows_key_code: vk,
                    native_key_code: (code + 8) as i32,
                    character: char as u16,
                    unmodified_character: char as u16,
                    ..Default::default()
                };
                host.send_key_event(Some(&event));
                if down && char != 0 {
                    event.type_ = KeyEventType::CHAR;
                    event.windows_key_code = char as i32;
                    host.send_key_event(Some(&event));
                }
            }
            _ => {}
        }
    }
}
fn decode(code: u32, shift: bool) -> Option<(i32, u8)> {
    let ch = match code {
        2..=13 => b"1234567890-="[(code - 2) as usize],
        16..=27 => b"qwertyuiop[]"[(code - 16) as usize],
        30..=40 => b"asdfghjkl;'"[(code - 30) as usize],
        44..=53 => b"zxcvbnm,./"[(code - 44) as usize],
        57 => b' ',
        14 => return Some((8, 8)),
        15 => return Some((9, 0)),
        28 => return Some((13, 13)),
        105 => return Some((37, 0)),
        106 => return Some((39, 0)),
        103 => return Some((38, 0)),
        108 => return Some((40, 0)),
        111 => return Some((46, 0)),
        102 => return Some((36, 0)),
        107 => return Some((35, 0)),
        _ => return None,
    };
    Some((
        ch.to_ascii_uppercase() as i32,
        if shift { ch.to_ascii_uppercase() } else { ch },
    ))
}
impl Seat {
    pub fn web(
        &mut self,
        action: mellow_surface::WebAction,
        browser: &Browser,
        host: &BrowserHost,
    ) {
        use mellow_surface::{Button, Edit, WebAction::*};
        match action {
            Load(url) => {
                if let Some(frame) = browser.main_frame() {
                    frame.load_url(Some(&CefString::from(url.as_str())));
                }
            }
            // The public can_go_* flags lag a commit until loading state
            // changes. GoBack/GoForward check the live controller themselves.
            Back => browser.go_back(),
            Forward => browser.go_forward(),
            Reload { fresh: true } => browser.reload_ignore_cache(),
            Reload { fresh: false } => browser.reload(),
            Stop => browser.stop_load(),
            ExitFullscreen => host.exit_fullscreen(0),
            Focus(focused) => host.set_focus(focused as i32),
            Zoom(percent) => host.set_zoom_level((percent as f64 / 100.0).log(1.2)),
            Find { ref text, .. } if text.is_empty() => host.stop_finding(1),
            Find {
                text,
                forward,
                next,
            } => host.find(
                Some(&CefString::from(text.as_str())),
                forward as i32,
                0,
                next as i32,
            ),
            Leave => host.send_mouse_move_event(Some(&self.mouse), 1),
            Click {
                button,
                down,
                count,
                modifiers,
            } => {
                let (button, flag) = match button {
                    Button::Left => (MouseButtonType::LEFT, 16),
                    Button::Middle => (MouseButtonType::MIDDLE, 32),
                    Button::Right => (MouseButtonType::RIGHT, 64),
                };
                self.mouse.modifiers = modifiers | if down { flag } else { 0 };
                if down {
                    host.set_focus(1);
                }
                host.send_mouse_click_event(
                    Some(&self.mouse),
                    button,
                    (!down) as i32,
                    count as i32,
                );
            }
            Key {
                code,
                modifiers,
                text,
                down,
            } => {
                let mut event = KeyEvent {
                    type_: if down {
                        KeyEventType::RAWKEYDOWN
                    } else {
                        KeyEventType::KEYUP
                    },
                    modifiers,
                    windows_key_code: code as i32,
                    character: text.encode_utf16().next().unwrap_or_default(),
                    unmodified_character: text
                        .to_lowercase()
                        .encode_utf16()
                        .next()
                        .unwrap_or_default(),
                    ..Default::default()
                };
                host.send_key_event(Some(&event));
                if down {
                    event.type_ = KeyEventType::CHAR;
                    for c in text.encode_utf16() {
                        event.character = c;
                        event.unmodified_character = c;
                        event.windows_key_code = c as i32;
                        host.send_key_event(Some(&event));
                    }
                }
            }
            // CEF requires a non-null range even when the current selection
            // should be used. This is CefRange::InvalidRange().
            Text(text) | Paste(text) => host.ime_commit_text(
                Some(&CefString::from(text.as_str())),
                Some(&Range {
                    from: u32::MAX,
                    to: u32::MAX,
                }),
                0,
            ),
            Edit(edit) => {
                if let Some(frame) = browser.focused_frame() {
                    match edit {
                        Edit::Cut => frame.cut(),
                        Edit::Copy => frame.copy(),
                        Edit::SelectAll => frame.select_all(),
                        Edit::Undo => frame.undo(),
                        Edit::Redo => frame.redo(),
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{moved, turn};

    #[test]
    fn a_turn_moves_the_distance_at_every_wheel_setting() {
        for lines in [1, 2, 3, 6, 20] {
            let mut rest = 0.;
            // Notches, and then the small steps of a touchpad.
            let steps = [120., -120.].into_iter().chain([1.; 50]).chain([-3.5; 20]);
            let (mut told, mut seen) = (0., 0.);
            for step in steps {
                told += step;
                seen += moved(turn(step, lines, &mut rest), lines);
                // The next turn can only be this much longer.
                let apart = (f64::from(lines) / 3.6).ceil();
                assert!((told - seen).abs() <= apart / 2. + 0.5, "{lines} lines");
            }
        }
        // One line, where CEF makes 119 of the obvious 432.
        assert_eq!(turn(120., 1, &mut 0.), 433);
        assert_eq!(turn(120., 3, &mut 0.), 144);
        // Scrolling is off, or goes by the page.
        assert_eq!(turn(120., 0, &mut 0.), 120);
        assert_eq!(turn(120., u32::MAX, &mut 0.), 120);
    }
}
