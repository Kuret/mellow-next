use super::compare::{Action, Command, Key, Point};
use super::{Button, Host, Input, SiteData, Size, WebAction};
use anyhow::{Context, Result};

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
                // Follow the helper that ordinary tabs use on Linux. The
                // other bundles show the extension as an engine of its own.
                #[cfg(all(target_os = "linux", not(feature = "windows-ubo")))]
                if let Some(binary) = super::ubo_helper().filter(|_| !self.is_restricted()) {
                    return self.linked(|tabs| tabs.chromium_ubo(binary, url, size));
                }
                let binary = super::cef_helper().context("The Chromium helper is missing.")?;
                self.linked(|tabs| tabs.chromium(binary, url, size, true))
            }
            #[cfg(any(target_os = "linux", all(windows, feature = "windows-ubo")))]
            "Chromium + uBO" => {
                let binary =
                    super::ubo_helper().context("The Chromium + uBO helper is missing.")?;
                self.linked(|tabs| tabs.chromium_ubo(binary, url, size))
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
                if matches!(gesture.action, Action::Typed(_)) {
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
                    // The app sends the keystroke that a ticket stands for.
                    Action::Navigation(_) | Action::Typed(_) | Action::Motion => {}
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
