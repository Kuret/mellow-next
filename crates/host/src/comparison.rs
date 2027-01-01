use super::compare::{Action, Command, Key, Point};
use super::{Button, Host, Input, SiteData, Size, Step, WebAction};
use anyhow::{Context, Result};
use std::num::NonZeroU32;

impl SiteData {
    /// Open a linked pane in this Space's own profile for an engine, in the
    /// process that serves its tabs. A click there acts on the account that
    /// is signed in to those tabs.
    pub fn compare(&mut self, engine: &str, url: String, size: Size) -> Result<Box<dyn Host>> {
        match engine {
            "Gecko" => {
                let binary = super::gecko_helper().context("The Gecko helper is missing.")?;
                self.linked(|tabs| tabs.gecko(binary, url, size))
            }
            "Chromium" => {
                // The same runtime and the same blocker as the tabs here.
                let chromium = super::chromium().context("The Chromium helper is missing.")?;
                self.linked(|tabs| tabs.open_chromium(&chromium, url, size))
            }
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            "Ladybird" => {
                let binary =
                    super::ladybird_browser_helper().context("The Ladybird helper is missing.")?;
                self.linked(|tabs| tabs.ladybird(binary, url, size))
            }
            #[cfg(target_os = "linux")]
            "WebKit" => {
                let binary = super::webkit_helper().context("The WebKit helper is missing.")?;
                self.linked(|tabs| tabs.webkit(binary, url, size, true))
            }
            _ => anyhow::bail!("This engine is unavailable on this device."),
        }
    }
}

/// Input for one comparison pane. A reflected event goes
/// straight to the renderer and can never reenter the user's input queue.
#[derive(Default)]
pub struct ComparisonPort {
    last: Option<(Point, Size)>,
}

impl ComparisonPort {
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// `answer` names the reply that this input follows from. The leading
    /// pane gets its input without one.
    pub fn send(
        &mut self,
        host: &mut dyn Host,
        size: Size,
        command: Command,
        answer: Option<NonZeroU32>,
    ) {
        match command {
            Command::Inspect(query) => host.web(WebAction::Compare(query)),
            Command::Cancel | Command::Slide { .. } => {
                self.reset();
                host.send(Input::Motion(-20., -20.));
                host.web(button(false));
                host.web(WebAction::Leave);
            }
            Command::Deliver(gesture) => {
                let at = gesture.at;
                let (x, y) = at.pixels(size.width() as f64, size.height() as f64);
                let mut steps = Vec::new();
                let moves = !matches!(gesture.action, Action::Navigation(_) | Action::Typed(_));
                if moves && (self.last != Some((at, size)) || gesture.action == Action::Motion) {
                    steps.push(Step::Motion(x, y));
                    self.last = Some((at, size));
                }
                match gesture.action {
                    Action::Press => steps.push(Step::Act(button(true))),
                    Action::Release => steps.push(Step::Act(button(false))),
                    Action::Wheel { dx, dy } => steps.push(Step::Wheel(dx as f64, dy as f64)),
                    Action::Glide { dx, dy } => steps.push(Step::Scroll(dx as f64, dy as f64)),
                    Action::Navigation(key) => steps.extend(navigation(key)),
                    // The app sends the keystroke that a ticket stands for.
                    Action::Typed(_) | Action::Motion => {}
                }
                if steps.is_empty() {
                    return;
                }
                let Some(answer) = answer else {
                    for step in steps {
                        match step {
                            Step::Motion(x, y) => host.send(Input::Motion(x, y)),
                            Step::Scroll(x, y) => host.send(Input::Scroll(x, y)),
                            Step::Wheel(x, y) => host.send(Input::Wheel(x, y)),
                            Step::Act(action) => host.web(action),
                        }
                    }
                    return;
                };
                // A dropped press leaves the pointer where it was.
                if gesture.action != Action::Motion {
                    self.reset();
                }
                host.bound(answer, steps);
            }
        }
    }
}

fn button(down: bool) -> WebAction {
    WebAction::Click {
        button: Button::Left,
        down,
        count: 1,
        modifiers: 0,
    }
}

fn navigation(key: Key) -> Vec<Step> {
    let code = match key {
        Key::Tab | Key::BackTab => 9,
        Key::End => 35,
        Key::Home => 36,
        Key::Left => 37,
        Key::Up => 38,
        Key::Right => 39,
        Key::Down => 40,
    };
    let press = |down| {
        Step::Act(WebAction::Key {
            code,
            down,
            modifiers: if key == Key::BackTab { 2 } else { 0 },
            text: String::new(),
        })
    };
    vec![Step::Act(WebAction::Focus(true)), press(true), press(false)]
}
