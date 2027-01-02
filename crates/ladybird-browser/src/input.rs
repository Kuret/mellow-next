//! Translate Mellow input to the standard WebDriver action sources. Do not
//! inject page scripts, use the system keyboard or read the clipboard.
use crate::browser::{Frozen, Window};
use anyhow::{Result, ensure};
use mellow_surface::{Button, Edit, Size, WebAction};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

/// What waits for the wheel to come to rest.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Later {
    Move(i32, i32),
    Roll(f64, f64),
}

#[derive(Default)]
pub struct Input {
    x: i32,
    y: i32,
    wheel: (f64, f64),
    /// Ladybird answers a wheel when its animation is over, a fifth of a
    /// second later. Keep painting until then, and add up what comes in.
    rolling: Option<(u64, Instant)>,
    /// A regular tab doesn't wait for its pointer to arrive. A page that is
    /// busy would hold up every other tab meanwhile.
    pub glides: bool,
    moving: Option<(u64, Instant)>,
    later: Vec<Later>,
    buttons: u8,
    keys: BTreeMap<u16, char>,
    modifiers: u32,
}

fn actions(driver: &mut Window<'_>, source: Value) -> Result<()> {
    driver.command("input.performActions", json!({"actions":[source]}))?;
    Ok(())
}

fn mouse(action: Value) -> Value {
    json!({"type":"pointer","id":"mouse","parameters":{"pointerType":"mouse"},"actions":[action]})
}

pub fn pointer(driver: &mut Window<'_>, action: Value) -> Result<()> {
    actions(driver, mouse(action))
}

fn keyboard(driver: &mut Window<'_>, keys: Vec<Value>) -> Result<()> {
    if !keys.is_empty() {
        actions(driver, json!({"type":"key","id":"keyboard","actions":keys}))?;
    }
    Ok(())
}

fn key(c: char, down: bool) -> Value {
    json!({"type":if down {"keyDown"} else {"keyUp"},"value":c})
}

fn text_char(c: char) -> bool {
    // WebDriver reserves private-use characters for modifier keys, shortcuts,
    // etc. Pasted or composed text is never a sequence of WebDriver commands.
    !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&c)
}

fn mapped(code: u16, text: &str, modifiers: u32) -> Option<char> {
    Some(match code {
        8 => '\u{e003}',
        9 => '\u{e004}',
        13 => '\u{e007}',
        27 => '\u{e00c}',
        32 => ' ',
        33..=40 => char::from_u32(0xe00e + (code - 33) as u32)?,
        45 => '\u{e016}',
        46 => '\u{e017}',
        _ if text.chars().count() == 1 => text.chars().next().filter(|c| text_char(*c))?,
        65..=90 if modifiers & 4 != 0 => char::from_u32(code as u32)?.to_ascii_lowercase(),
        _ => return None,
    })
}

impl Input {
    pub fn position(&self) -> (i32, i32) {
        (self.x, self.y)
    }

    /// How long the page has had a pointer move without answering it.
    pub fn unanswered(&self) -> Option<std::time::Duration> {
        self.moving.map(|(_, since)| since.elapsed())
    }

    pub fn cut(&mut self, driver: &mut Window<'_>) -> Result<()> {
        self.calm(driver)?;
        let mut keys = Vec::new();
        self.set_modifiers(0, &mut keys);
        keys.extend([key('\u{e017}', true), key('\u{e017}', false)]);
        keyboard(driver, keys)
    }

    pub fn motion(&mut self, driver: &mut Window<'_>, size: Size, x: f64, y: f64) -> Result<()> {
        let x = (x as i32).clamp(0, size.width() as i32 - 1);
        let y = (y as i32).clamp(0, size.height() as i32 - 1);
        self.wait(Later::Move(x, y));
        self.advance(driver)
    }

    fn wait(&mut self, next: Later) {
        // The pointer is there already. Each step of a linked scroll says
        // where it is.
        let there = self.heading();
        if self.rolling.is_some() && matches!(next, Later::Move(x, y) if (x, y) == there) {
            return;
        }
        match (self.later.last_mut(), next) {
            (Some(Later::Move(x, y)), Later::Move(to_x, to_y)) => (*x, *y) = (to_x, to_y),
            (Some(Later::Roll(x, y)), Later::Roll(dx, dy)) => {
                *x += dx;
                *y += dy;
            }
            _ => self.later.push(next),
        }
    }

    /// Where the pointer is once everything is through.
    pub fn heading(&self) -> (i32, i32) {
        let moved = self.later.iter().rev().find_map(|later| match later {
            Later::Move(x, y) => Some((*x, *y)),
            Later::Roll(..) => None,
        });
        moved.unwrap_or((self.x, self.y))
    }

    /// Go on with what waited, unless the wheel still turns.
    pub fn advance(&mut self, driver: &mut Window<'_>) -> Result<()> {
        for sent in [&mut self.rolling, &mut self.moving] {
            if let Some((sequence, since)) = *sent {
                if driver.browser.running(sequence) {
                    ensure!(since.elapsed() < crate::ipc::TIMEOUT, Frozen);
                    return Ok(());
                }
                *sent = None;
            }
        }
        while !self.later.is_empty() && self.rolling.is_none() && self.moving.is_none() {
            match self.later.remove(0) {
                Later::Move(x, y) => {
                    (self.x, self.y) = (x, y);
                    let action =
                        json!({"type":"pointerMove","origin":"viewport","duration":0,"x":x,"y":y});
                    if self.glides {
                        let sequence = driver
                            .begin("input.performActions", json!({"actions":[mouse(action)]}))?;
                        self.moving = Some((sequence, Instant::now()));
                    } else {
                        pointer(driver, action)?;
                    }
                }
                Later::Roll(dx, dy) => {
                    let (x, y) = self.wheel_step(dx, dy);
                    if (x, y) == (0, 0) {
                        continue;
                    }
                    let action = json!({"type":"scroll","origin":"viewport","duration":0,
                        "x":self.x,"y":self.y,"deltaX":x,"deltaY":y});
                    let wheel = json!({"type":"wheel","id":"wheel","actions":[action]});
                    let sequence =
                        driver.begin("input.performActions", json!({"actions":[wheel]}))?;
                    self.rolling = Some((sequence, Instant::now()));
                }
            }
        }
        Ok(())
    }

    /// A click or a key comes after everything before it.
    pub fn calm(&mut self, driver: &mut Window<'_>) -> Result<()> {
        loop {
            self.advance(driver)?;
            let Some((sequence, _)) = self.rolling.take().or_else(|| self.moving.take()) else {
                return Ok(());
            };
            driver.browser.finish(sequence)?;
        }
    }

    fn wheel_step(&mut self, dx: f64, dy: f64) -> (i32, i32) {
        let x = self.wheel.0 + dx;
        let y = self.wheel.1 + dy;
        self.wheel = (x - x.round(), y - y.round());
        (x.round() as i32, y.round() as i32)
    }

    pub fn scroll(&mut self, driver: &mut Window<'_>, dx: f64, dy: f64) -> Result<()> {
        self.wait(Later::Roll(dx, dy));
        self.advance(driver)
    }

    fn set_modifiers(&mut self, requested: u32, keys: &mut Vec<Value>) {
        for (flag, value) in [(2, '\u{e008}'), (4, '\u{e009}'), (8, '\u{e00a}')] {
            if (self.modifiers ^ requested) & flag != 0 {
                keys.push(key(value, requested & flag != 0));
            }
        }
        self.modifiers = requested;
    }

    /// Where the pointer already is, in the document that asked for it.
    pub fn button(&mut self, driver: &mut Window<'_>, down: bool) -> Result<()> {
        self.calm(driver)?;
        if (self.buttons & 1 != 0) != down {
            let kind = if down { "pointerDown" } else { "pointerUp" };
            pointer(driver, json!({"type":kind,"button":0}))?;
            self.buttons ^= 1;
        }
        Ok(())
    }

    pub fn release(&mut self, driver: &mut Window<'_>) -> Result<()> {
        self.calm(driver)?;
        if self.buttons != 0 || !self.keys.is_empty() || self.modifiers != 0 {
            driver.release()?;
        }
        self.buttons = 0;
        self.wheel = (0., 0.);
        self.keys.clear();
        self.modifiers = 0;
        Ok(())
    }

    pub fn handle(&mut self, driver: &mut Window<'_>, web: WebAction) -> Result<bool> {
        self.calm(driver)?;
        let mut keys = Vec::new();
        match web {
            WebAction::Click {
                button,
                down,
                modifiers,
                ..
            } => {
                let b: u8 = match button {
                    Button::Left => 0,
                    Button::Middle => 1,
                    Button::Right => 2,
                };
                if (self.buttons & (1 << b) != 0) == down {
                    return Ok(true);
                }
                self.set_modifiers(modifiers, &mut keys);
                keyboard(driver, std::mem::take(&mut keys))?;
                let kind = if down { "pointerDown" } else { "pointerUp" };
                pointer(driver, json!({"type":kind,"button":b}))?;
                self.buttons ^= 1 << b;
            }
            WebAction::Key {
                code,
                down,
                text,
                modifiers,
            } => {
                if down {
                    let Some(c) = mapped(code, &text, modifiers) else {
                        return Ok(text.is_empty());
                    };
                    if let Some(old) = self.keys.insert(code, c)
                        && old != c
                    {
                        keys.push(key(old, false));
                    }
                    self.set_modifiers(modifiers, &mut keys);
                    keys.push(key(c, true));
                } else if let Some(c) = self.keys.remove(&code) {
                    keys.push(key(c, false));
                }
            }
            WebAction::Text(text) | WebAction::Paste(text) | WebAction::CommitComposition(text) => {
                // A literal line feed inserts text. Sending WebDriver's Enter
                // key instead could submit a form halfway through a paste.
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if !text.chars().all(|c| text_char(c) || c == '\n') {
                    return Ok(false);
                }
                self.set_modifiers(0, &mut keys);
                for c in text.chars() {
                    keys.extend([key(c, true), key(c, false)]);
                    if keys.len() >= 512 {
                        keyboard(driver, std::mem::take(&mut keys))?;
                    }
                }
            }
            WebAction::Edit(edit) => {
                let c = match edit {
                    Edit::SelectAll => 'a',
                    Edit::Undo => 'z',
                    Edit::Redo => 'y',
                    _ => return Ok(false),
                };
                self.set_modifiers(4, &mut keys);
                keys.extend([key(c, true), key(c, false)]);
            }
            WebAction::Focus(false) => self.release(driver)?,
            WebAction::Focus(true) => {
                driver.command("browsingContext.activate", json!({}))?;
            }
            WebAction::Leave
            | WebAction::Zoom(100)
            | WebAction::FinishComposition
            | WebAction::CancelComposition
            | WebAction::Compose { .. }
            | WebAction::Accessibility(_)
            | WebAction::Mute(_) => (),
            _ => return Ok(false),
        }
        if self.keys.is_empty() && self.buttons == 0 {
            self.set_modifiers(0, &mut keys);
        }
        keyboard(driver, keys)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_wheel_steps_survive_several_events() {
        let mut input = Input::default();
        let mut total = (0, 0);
        for _ in 0..10 {
            let (x, y) = input.wheel_step(-0.2, 0.3);
            total.0 += x;
            total.1 += y;
        }
        assert_eq!(total, (-2, 3));
    }

    #[test]
    fn a_turning_wheel_adds_up_what_follows() {
        let mut input = Input {
            x: 5,
            y: 5,
            rolling: Some((1, Instant::now())),
            ..Input::default()
        };
        use Later::{Move, Roll};
        // Every notch of a linked scroll says where the pointer is.
        for next in [Move(5, 5), Roll(0., 120.), Move(5, 5), Roll(0., 120.)] {
            input.wait(next);
        }
        assert_eq!(input.later, [Roll(0., 240.)]);
        for next in [
            Move(9, 9),
            Move(7, 7),
            Roll(0., -40.),
            Move(7, 7),
            Roll(0., 10.),
        ] {
            input.wait(next);
        }
        assert_eq!(input.later, [Roll(0., 240.), Move(7, 7), Roll(0., -30.)]);
    }

    #[test]
    fn only_explicit_key_codes_can_press_special_keys() {
        assert_eq!(mapped(13, "\r", 0), Some('\u{e007}'));
        assert_eq!(mapped(37, "", 0), Some('\u{e012}'));
        assert_eq!(mapped(65, "A", 2), Some('A'));
        assert_eq!(mapped(65, "", 4), Some('a'));
        assert_eq!(mapped(0, "é", 0), Some('é'));
        assert_eq!(mapped(0, "\u{e009}", 0), None);
        assert!(!text_char('\u{e003}'));
        assert!(!text_char('\n'));
    }
}
