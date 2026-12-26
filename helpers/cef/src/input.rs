use cef::*;
use mellow_surface::Input;

#[derive(Default)]
pub(super) struct Seat {
    mouse: MouseEvent,
    shift: bool,
}
impl Seat {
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
            Input::Scroll(x, y) => host.send_mouse_wheel_event(
                Some(&self.mouse),
                (-x).round() as i32,
                (-y).round() as i32,
            ),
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
