//! Local, short-lived input matching between engine panes.
//! There is no tab, profile, URL, typed text or network client on the
//! channel to a renderer. [`Follow`] compares addresses in the app only.
mod follow;
mod pixels;
mod replay;
pub use follow::*;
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

/// A named element around the pointer, and the point's place inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nest {
    pub key: [u32; 2],
    pub at: Point,
}

/// What the leading engine saw under the pointer. Every clue is a separate
/// checksum, so a peer can weigh the ones that still hold. They detect
/// unintended differences. Never use them as a security boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub origin: [u32; 2],
    /// Kind, id, test id, name, label, destination and place in the tree.
    pub keys: [[u32; 2]; 7],
    /// Position among equal controls, and how many there are.
    pub nth: [u16; 2],
    pub spot: Point,
    pub within: Point,
    /// A switch, disclosure or the selected option.
    pub state: [u32; 2],
    pub flags: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nest: Vec<Nest>,
    /// Signed for right-to-left horizontal scroll containers.
    pub offset: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<ScrollAnchor>,
}

impl Target {
    /// A password, one-time code, card detail or local file.
    pub const SECRET: u8 = 1;
    /// Submits a form that holds such a field.
    pub const GUARD: u8 = 2;
    pub const CONSENT: u8 = 4;
    pub const SELECT: u8 = 8;
    pub const LABELLED: u8 = 16;

    pub fn is(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    fn unfocused(&self) -> bool {
        self.keys == [[0; 2]; 7]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    Hover,
    Press,
    Drag,
    Release,
    ScrollX,
    ScrollY,
    // Read the original scroller again, wherever it is now. Never apply
    // an offset in the pane that leads.
    MeasureX,
    MeasureY,
    AlignX,
    AlignY,
    // Find the focused field, and focus the same one in a follower.
    Keyboard,
    Viewport,
    // Locate the frame that holds the control, one level at a time.
    Frame,
    // Read and apply the selected option of a drop-down list.
    Choice,
    Choose,
    // Inspect an empty text control, then insert only the renderer's
    // fixed sample. Neither request carries text or keyboard input.
    SampleField,
    InsertSample,
    // Native touch after the finger has moved beyond the tap threshold.
    PanX,
    PanY,
}

/// The place of a frame in its parent. The size only tells apart frames
/// that their parent doesn't list, such as those in a shadow tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRef {
    pub index: u16,
    pub width: u16,
    pub height: u16,
}

pub const MAX_FRAMES: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub id: NonZeroU32,
    pub at: Point,
    pub purpose: Purpose,
    /// Empty for the page itself. A helper asks every frame below it
    /// otherwise, and only the one this path names answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frame: Vec<FrameRef>,
    /// Scroll a frame into view on the way to a control inside it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reveal: bool,
    pub expected: Option<Target>,
}

/// A box in fractions of its frame's viewport. It may reach outside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area(pub [i32; 4]);

impl Area {
    pub const WHOLE: Self = Self([0, 0, 65535, 65535]);

    /// A point or box inside this area, in the coordinates around it.
    fn outward(self, inner: Self) -> Self {
        let [x, y, w, h] = self.0.map(i64::from);
        let [a, b, c, d] = inner.0.map(i64::from);
        let scale = |v: i64, size: i64| v * size / 65535;
        let fit = |v: i64| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        Self([
            fit(x + scale(a, w)),
            fit(y + scale(b, h)),
            fit(scale(c, w)),
            fit(scale(d, h)),
        ])
    }

    fn point(self, at: Point) -> Point {
        let Self([x, y, ..]) = self.outward(Self([at.x.into(), at.y.into(), 0, 0]));
        let fit = |v: i32| v.clamp(0, u16::MAX.into()) as u16;
        Point {
            x: fit(x),
            y: fit(y),
        }
    }

    /// The same part of another box. A drag keeps to the control it began
    /// on, even when that control has a different size elsewhere.
    fn carry(self, at: Point, to: Self) -> Point {
        let axis = |v: u16, start: i32, size: i32, other: i32, length: i32| {
            let part = (f64::from(v) - f64::from(start)) / f64::from(size.max(1));
            (f64::from(other) + part * f64::from(length)).clamp(0., 65535.) as u16
        };
        let ([x, y, w, h], [a, b, c, d]) = (self.0, to.0);
        Point {
            x: axis(at.x, x, w, a, c),
            y: axis(at.y, y, h, b, d),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub at: Point,
    pub area: Area,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub width: std::num::NonZeroU16,
    pub height: std::num::NonZeroU16,
}

/// Longest question or answer, in bytes.
pub const MAX_MESSAGE: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The point is inside this frame. Ask there instead.
    Frame {
        id: NonZeroU32,
        frame: FrameRef,
        area: Area,
        at: Point,
        target: Target,
    },
}

impl Reply {
    pub fn id(&self) -> NonZeroU32 {
        match self {
            Self::Hit { id, .. } | Self::Viewport { id, .. } | Self::Frame { id, .. } => *id,
        }
    }

    /// A size report can never authorize a gesture, even if a renderer
    /// returns it with the id of an outstanding hit test.
    pub fn hit(self) -> Result<Sample, Reason> {
        match self {
            Self::Hit { result, .. } => result,
            Self::Viewport { .. } | Self::Frame { .. } => Err(Reason::Layout),
        }
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("serializable comparison answer")
    }

    pub fn stopped(id: NonZeroU32, reason: Reason) -> Self {
        Self::Hit {
            id,
            result: Err(reason),
        }
    }

    pub fn parse(json: &str) -> Option<Self> {
        if json.len() > MAX_MESSAGE {
            return None;
        }
        serde_json::from_str(json).ok()
    }
}

/// A frame that isn't the one in question answers `null`, which is no reply.
/// The same fixed DOM routine runs in Chromium, Gecko and the mobile adapters.
pub const TARGET_SCRIPT: &str = include_str!("target.js");

impl Probe {
    /// This expression is built locally from typed data. No script, URL,
    /// selector or text from a caller is inserted into JavaScript.
    pub fn expression(&self) -> String {
        format!(
            "JSON.stringify(({TARGET_SCRIPT})(document,{}))",
            self.json()
        )
    }

    pub fn json(&self) -> String {
        // Only fixed enums and bounded numbers can reach the renderer.
        serde_json::to_string(self).expect("serializable comparison query")
    }

    pub fn parse(json: &str) -> Option<Self> {
        if json.len() > MAX_MESSAGE {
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
        assert!(Reply::parse(&" ".repeat(MAX_MESSAGE + 1)).is_none());
    }
}
