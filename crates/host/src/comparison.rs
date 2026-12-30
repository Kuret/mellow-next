use super::compare::{Action, Command, Key, Point};
use super::{Button, Host, Input, Size, WebAction};

/// Input for one disposable comparison pane. A reflected event goes
/// straight to the renderer and can never reenter the user's input queue.
#[derive(Default)]
pub struct ComparisonPort {
    last: Option<(Point, Size)>,
}

impl ComparisonPort {
    pub fn reset(&mut self) {
        self.last = None;
    }

    pub fn send(&mut self, host: &mut dyn Host, size: Size, command: Command) {
        match command {
            Command::Inspect(query) => host.web(WebAction::Compare(query)),
            Command::Cancel | Command::Slide { .. } => {
                self.reset();
                host.send(Input::Motion(-20., -20.));
                button(host, false);
                host.web(WebAction::Leave);
            }
            Command::Deliver(gesture) => {
                if let Action::Navigation(key) = gesture.action {
                    navigation(host, key);
                    return;
                }
                let at = gesture.at;
                if self.last != Some((at, size)) || gesture.action == Action::Motion {
                    let (x, y) = at.pixels(size.width() as f64, size.height() as f64);
                    host.send(Input::Motion(x, y));
                    self.last = Some((at, size));
                }
                match gesture.action {
                    Action::Press => button(host, true),
                    Action::Release => button(host, false),
                    Action::Wheel { dx, dy } => host.send(Input::Scroll(dx as f64, dy as f64)),
                    Action::Navigation(_) | Action::Motion => {}
                }
            }
        }
    }
}

fn button(host: &dyn Host, down: bool) {
    host.web(WebAction::Click {
        button: Button::Left,
        down,
        count: 1,
        modifiers: 0,
    });
}

fn navigation(host: &dyn Host, key: Key) {
    let code = match key {
        Key::Tab | Key::BackTab => 9,
        Key::End => 35,
        Key::Home => 36,
        Key::Left => 37,
        Key::Up => 38,
        Key::Right => 39,
        Key::Down => 40,
    };
    host.web(WebAction::Focus(true));
    for down in [true, false] {
        host.web(WebAction::Key {
            code,
            down,
            modifiers: if key == Key::BackTab { 2 } else { 0 },
            text: String::new(),
        });
    }
}
