//! Local, short-lived input matching between disposable engine panes.
//! There is no tab, profile, URL, typed text or network client on this channel.
mod pixels;
mod replay;
pub use pixels::*;
pub use replay::*;

use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

/// Fractions of the visible viewport. The same representation describes a
/// point within an element, even when the panes have different scale factors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

impl Point {
    pub fn from_ratio(x: f64, y: f64) -> Option<Self> {
        fn ratio(t: f64) -> Option<u16> {
            (0.0..=1.0)
                .contains(&t)
                .then(|| (t * u16::MAX as f64).round() as u16)
        }
        Some(Self {
            x: ratio(x)?,
            y: ratio(y)?,
        })
    }

    pub fn pixels(self, w: f64, h: f64) -> (f64, f64) {
        let scale = |p: u16, len: f64| (p as f64 * len / u16::MAX as f64).min((len - 1.).max(0.));
        (scale(self.x, w), scale(self.y, h))
    }
}

/// A named content item that crosses the same point in two scroll regions.
/// The name stays in the renderer. Both positions are fractions of 65535.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScrollAnchor {
    pub key: [u32; 2],
    pub item: u16,
    pub viewport: u16,
}

/// A scrollable parent that could receive a wheel at a nested list's edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScrollParent {
    pub node: [u32; 2],
    pub offset: i16,
}

/// A hint from the source engine for a single action. These opaque checksums
/// detect unintended differences. Never use them as a security boundary.
/// A receiver must also hit-test and enforce its own control restrictions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub page: [u32; 2],
    pub node: [u32; 2],
    pub focus: [u32; 2],
    pub within: Point,
    /// Signed for right-to-left horizontal scroll containers.
    pub offset: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<ScrollAnchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer: Option<ScrollParent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    Hover,
    Press,
    Drag,
    Release,
    ScrollX,
    ScrollY,
    // Locate the original scroller in the leader, even if a nested
    // list has moved under the pointer. Never apply the old offset.
    MeasureX,
    MeasureY,
    AlignX,
    AlignY,
    Keyboard,
    Viewport,
    // Inspect an empty text control, then insert only the renderer's
    // fixed sample. Neither request carries text or keyboard input.
    SampleField,
    InsertSample,
    // Native touch after the finger has moved beyond the tap threshold.
    PanX,
    PanY,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub id: NonZeroU32,
    pub at: Point,
    pub purpose: Purpose,
    pub expected: Option<Target>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub at: Point,
    pub target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    Page,
    Focus,
    Layout,
    Control,
    Sensitive,
    Prompt,
    Interrupted,
    Timeout,
    Paused,
}

impl Target {
    pub fn matches(self, other: Self) -> Result<(), Reason> {
        if self.page != other.page {
            return Err(Reason::Page);
        }
        if self.focus != other.focus {
            return Err(Reason::Focus);
        }
        if self.node != other.node {
            return Err(Reason::Control);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub width: std::num::NonZeroU16,
    pub height: std::num::NonZeroU16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Reply {
    Hit {
        id: NonZeroU32,
        result: Result<Sample, Reason>,
    },
    Viewport {
        id: NonZeroU32,
        viewport: Viewport,
    },
}

impl Reply {
    pub fn id(self) -> NonZeroU32 {
        match self {
            Self::Hit { id, .. } | Self::Viewport { id, .. } => id,
        }
    }

    /// A size report can never authorize a gesture, even if a renderer
    /// returns it with the id of an outstanding hit test.
    pub fn hit(self) -> Result<Sample, Reason> {
        match self {
            Self::Hit { result, .. } => result,
            Self::Viewport { .. } => Err(Reason::Layout),
        }
    }

    pub fn json(self) -> String {
        serde_json::to_string(&self).expect("serializable comparison answer")
    }

    pub fn stopped(id: NonZeroU32, reason: Reason) -> Self {
        Self::Hit {
            id,
            result: Err(reason),
        }
    }

    pub fn parse(json: &str) -> Option<Self> {
        if json.len() > 1024 {
            return None;
        }
        serde_json::from_str(json).ok()
    }
}

/// The same fixed DOM routine runs in Chromium, Gecko and the mobile adapters.
pub const TARGET_SCRIPT: &str = include_str!("target.js");

impl Probe {
    /// This expression is built locally from typed data. No script, URL,
    /// selector or text from a caller is inserted into JavaScript.
    pub fn expression(self) -> String {
        format!(
            "JSON.stringify(({TARGET_SCRIPT})(document,{}))",
            self.json()
        )
    }

    pub fn json(self) -> String {
        // Only fixed enums and bounded numbers can reach the renderer.
        serde_json::to_string(&self).expect("serializable comparison query")
    }

    pub fn parse(json: &str) -> Option<Self> {
        if json.len() > 1024 {
            return None;
        }
        serde_json::from_str(json).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_stay_in_view() {
        let end = Point::from_ratio(1., 1.).unwrap();
        assert_eq!(end.pixels(320., 200.), (319., 199.));
        assert!(Point::from_ratio(f64::NAN, 0.).is_none());
        assert!(Point::from_ratio(0., -0.01).is_none());
        let (x, y) = Point::from_ratio(0.5, 0.25).unwrap().pixels(768., 540.);
        assert!((x - 384.).abs() < 0.01 && (y - 135.).abs() < 0.01);
    }

    #[test]
    fn strict_probe_has_no_script_or_text_parameter() {
        let query = r#"{"id":7,"at":{"x":1,"y":65535},"purpose":"Press","expected":null}"#;
        assert_eq!(Probe::parse(query).unwrap().json(), query);
        for bad in [
            query.replace("65535", "65536"),
            query.replace("Press", "Text"),
            query.replace(":7", ":0"),
            query.replace("{\"id\"", "{\"text\":\"do not replay\",\"id\""),
        ] {
            assert_eq!(Probe::parse(&bad), None);
        }
        assert!(Reply::parse(r#"{"id":1,"result":{"Err":"Sensitive"}}"#).is_some());
        assert!(Reply::parse(r#"{"id":1,"result":{"Err":"Click"}}"#).is_none());
        assert!(Reply::parse(&" ".repeat(1025)).is_none());
    }
}
