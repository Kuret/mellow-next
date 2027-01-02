use crate::browser::{Rejected, State, Window};
use anyhow::Result;
use mellow_surface::{Button, Pointer, WebEvent, web_url};
use serde_json::Value;

pub struct Hit {
    pub link: String,
    pub cursor: Pointer,
    pub editable: bool,
    blank: bool,
}

impl Hit {
    pub fn read(window: &mut Window<'_>, at: (i32, i32)) -> Result<Self> {
        Self::parse(window.evaluate(&Self::question(at)))
    }

    /// The script that says what is at a point.
    pub fn question((x, y): (i32, i32)) -> String {
        format!("{}({x},{y})", include_str!("point.js"))
    }

    pub fn parse(reply: Result<Value>) -> Result<Self> {
        let value = match reply {
            Ok(raw) => raw
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok()),
            Err(error) if error.is::<Rejected>() => None,
            Err(error) => return Err(error),
        }
        .unwrap_or_default();
        let link = value["url"]
            .as_str()
            .filter(|url| web_url(url))
            .unwrap_or_default();
        let editable = value["editable"] == true;
        let cursor = match value["cursor"].as_str() {
            Some("pointer") => Pointer::Hand,
            Some("text" | "vertical-text") => Pointer::Text,
            Some("crosshair") => Pointer::Cross,
            Some("grab") => Pointer::Grab,
            Some("grabbing") => Pointer::Grabbing,
            Some("ew-resize" | "e-resize" | "w-resize" | "col-resize") => Pointer::Horizontal,
            Some("ns-resize" | "n-resize" | "s-resize" | "row-resize") => Pointer::Vertical,
            Some("not-allowed" | "no-drop") => Pointer::Forbidden,
            _ if !link.is_empty() => Pointer::Hand,
            _ if editable => Pointer::Text,
            _ => Pointer::Default,
        };
        Ok(Self {
            link: link.to_owned(),
            editable,
            cursor,
            blank: value["blank"] == true,
        })
    }
}

/// A normal foreground tab may hand a link to the shell only when the
/// same pointer press and release identify it on the same document.
pub struct Press {
    button: Button,
    link: String,
    background: bool,
    stamp: u64,
}

impl Press {
    pub fn down(hit: Hit, state: &State, button: Button, modifiers: u32) -> Option<Self> {
        let background = button == Button::Middle || modifiers & 4 != 0;
        if hit.link.is_empty()
            || (!hit.blank && !background)
            || !matches!(button, Button::Left | Button::Middle)
            || !state.share
            || state.failed
            || state.loading
        {
            return None;
        }
        Some(Self {
            button,
            link: hit.link,
            background,
            stamp: state.stamp,
        })
    }

    pub fn matches(&self, button: Button) -> bool {
        self.button == button
    }

    pub fn release(self, hit: Hit, state: &State) -> Option<WebEvent> {
        (self.link == hit.link
            && self.stamp == state.stamp
            && state.share
            && !state.failed
            && !state.loading)
            .then_some(WebEvent::Open {
                url: self.link,
                background: self.background,
            })
    }
}
