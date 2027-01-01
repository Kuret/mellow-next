//! Local, short-lived input matching between engine panes.
//! There is no tab, profile, URL, typed text or network client on the
//! channel to a renderer. [`Follow`] compares addresses in the app only.
mod follow;
mod gate;
mod pixels;
mod replay;
pub use follow::*;
pub use gate::{Instruction, Mode};
pub use pixels::*;
pub use replay::*;

use serde::{Deserialize, Serialize};
use std::{num::NonZeroU32, sync::LazyLock};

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

/// What a control is about, in checksums. Another page has to show the same
/// before it gets a click, a choice or a key there. Ids never settle it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    /// How many levels up the block around it is.
    pub up: u8,
    pub text: [u32; 2],
    /// Zero while one of them has no address yet.
    pub pictures: [u32; 2],
    /// What the fields around it show. Never what a private one holds.
    pub values: [u32; 2],
    /// The same for the whole form that it belongs to.
    pub form: [u32; 2],
    /// Everything that is selected on the page, also outside this block.
    pub chosen: [u32; 2],
    /// The closest heading before it, and how far out that was found.
    pub scope: u8,
    pub title: [u32; 2],
    /// The page inside a frame. The app compares the address of the top one.
    pub place: [u32; 2],
}

/// The checksum that target.js makes of a name. Zero means no name.
pub fn fingerprint(name: &str) -> [u32; 2] {
    name.encode_utf16()
        .fold([2_166_136_261, 5381], |[a, b], c| {
            [
                (a ^ u32::from(c)).wrapping_mul(16_777_619),
                b.wrapping_mul(33) ^ u32::from(c),
            ]
        })
}

/// What the leading engine saw under the pointer. Every clue is a separate
/// checksum. Kind, label and destination all have to hold before a peer
/// counts as the same control.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub origin: [u32; 2],
    /// Kind, id, test id, name, label, destination and place in the tree.
    pub keys: [[u32; 2]; 7],
    pub spot: Point,
    pub within: Point,
    /// A switch, disclosure or the selected option.
    pub state: [u32; 2],
    pub flags: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    /// Signed for right-to-left horizontal scroll containers.
    pub offset: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<ScrollAnchor>,
}

impl Target {
    /// A password, one-time code, card detail or local file.
    pub const SECRET: u16 = 1;
    /// Could sign in, pay or confirm something. Anything around it that is
    /// private, or that can't be looked into, is enough.
    pub const GUARD: u16 = 2;
    pub const CONSENT: u16 = 4;
    pub const SELECT: u16 = 8;
    pub const LABELLED: u16 = 16;
    /// A button. Space and Enter press it while it has focus.
    pub const ACTS: u16 = 32;
    /// Nothing on the page tells this control from another one.
    pub const TWIN: u16 = 64;
    /// Text or empty space.
    pub const STILL: u16 = 128;
    /// A field or list that is known to hold nothing private.
    pub const ORDINARY: u16 = 256;
    /// A field that nothing says anything about. Treat it as private.
    pub const UNKNOWN: u16 = 512;
    /// These two say how a page gets to this place. Move there in an animation
    /// if it is near.
    pub const GLIDES: u16 = 1024;
    /// Only answer once the page stands still.
    pub const RESTS: u16 = 2048;

    pub fn is(&self, flag: u16) -> bool {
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
    // Did the last press reach the control that answered for it?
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
    // See which frame is on top at a point, before a click goes there.
    Cover,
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

/// One frame below a page. The helper that answered gives out the number,
/// for the document its own engine says is inside that element. A page
/// can't choose or guess what it stands for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameRef {
    pub id: u32,
}

pub const MAX_FRAMES: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub id: NonZeroU32,
    pub at: Point,
    pub purpose: Purpose,
    /// Empty for the page itself. Otherwise the helper asks only the frame
    /// at the end of this path.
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

    /// A point inside this area, in the coordinates around it. None if it is
    /// out of sight there.
    fn shows(self, at: Point) -> Option<Point> {
        let Self([x, y, ..]) = self.outward(Self([at.x.into(), at.y.into(), 0, 0]));
        Some(Point {
            x: x.try_into().ok()?,
            y: y.try_into().ok()?,
        })
    }

    /// Less than half a pixel between two looks is rounding.
    fn rests(self, before: Self) -> bool {
        const STILL: u32 = 32;
        let mut sides = self.0.iter().zip(before.0);
        sides.all(|(a, b)| a.abs_diff(b) <= STILL)
    }

    /// Less than a pixel beside it is rounding.
    fn contains(self, at: Point) -> bool {
        const EDGE: i32 = 64;
        let [x, y, w, h] = self.0;
        let inside = |v: u16, start: i32, size: i32| {
            (start - EDGE..=start.saturating_add(size).saturating_add(EDGE)).contains(&v.into())
        };
        inside(at.x, x, w) && inside(at.y, y, h)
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub at: Point,
    pub area: Area,
    pub target: Target,
    /// A random mark for this document alone, and how many keys it has had.
    #[serde(default)]
    pub page: [u32; 2],
    #[serde(default)]
    pub beat: u32,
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
    /// Something was dragged to another place on the page.
    Drag,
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

/// What fields, buttons and cookie dialogs are called, and the names that the
/// consent platforms use. target.js and the Ladybird helper both read it.
pub const WORDS: &str = include_str!("words.json");

/// The same fixed DOM routine runs in Chromium, Gecko and the mobile adapters.
pub const TARGET_SCRIPT: &str = concat!(
    "const mellowWords = ",
    include_str!("words.json"),
    ";\n",
    include_str!("target.js")
);

/// The same without comments, indentation and most of its lines.
fn compact() -> &'static str {
    static SCRIPT: LazyLock<String> = LazyLock::new(|| shorten(TARGET_SCRIPT));
    &SCRIPT
}

/// Marks what Ladybird's helper decides in Rust, or refuses.
const OWN: &str = "// Ladybird's helper does this part by itself.";

/// Ladybird takes no more than 64 KB at a time. Its helper decides about
/// presses by itself, so its copy goes without what cookie dialogs are called
/// and without the check of a press that arrives.
fn brief() -> &'static str {
    static SCRIPT: LazyLock<String> = LazyLock::new(|| {
        let mut words: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_str(WORDS).expect("lists of words");
        for (name, list) in &mut words {
            if name.starts_with("consent_") {
                list.clear();
            }
        }
        let words = serde_json::to_string(&words).expect("lists of words");
        let mut parts = include_str!("target.js").split(OWN);
        let mut script = format!("const mellowWords = {words};\n");
        script.push_str(parts.next().unwrap_or_default());
        for part in parts {
            let (_, rest) = part.split_once("// So far that part.").expect("an end");
            script.push_str(rest);
        }
        shorten(&script)
    });
    &SCRIPT
}

fn shorten(script: &str) -> String {
    script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .flat_map(|line| {
            // A statement can't end here, so the next line can follow.
            let goes_on = line.ends_with(['{', ';', ',', '(', '[']);
            [line, if goes_on { "" } else { "\n" }]
        })
        .collect()
}

/// Prepares a world that the page's scripts can't reach. It keeps what it
/// has seen of its document until that document goes away.
pub fn world_script() -> String {
    format!(
        "{{{}\nconst memory = {{frames: true}};\nglobalThis.mellowAsk = (probe) => JSON.stringify(mellowTarget(document, probe, undefined, memory));\nglobalThis.mellowFrame = () => memory.frame;}}",
        compact()
    )
}

impl Probe {
    /// For a world of our own, where [`world_script`] ran once before.
    pub fn call(&self) -> String {
        format!("mellowAsk({})", self.json())
    }

    /// This expression is built locally from typed data. No script, URL,
    /// selector or text from a caller is inserted into JavaScript. What it
    /// has to remember stays with the document, in the world that it ran in.
    pub fn expression(&self) -> String {
        self.within(compact())
    }

    /// The same for Ladybird, which never presses anything by it.
    pub fn brief_expression(&self) -> String {
        self.within(brief())
    }

    fn within(&self, script: &str) -> String {
        format!(
            "(()=>{{{script}\nreturn JSON.stringify(mellowTarget(document,{},undefined,globalThis.mellowSeen??={{}}));}})()",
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
    fn the_script_fits_in_one_message() {
        // With the longest question there is.
        let most = [u32::MAX; 2];
        let context = Context {
            up: u8::MAX,
            text: most,
            pictures: most,
            values: most,
            form: most,
            chosen: most,
            scope: u8::MAX,
            title: most,
            place: most,
        };
        let end = Point::from_ratio(1., 1.).unwrap();
        let probe = Probe {
            id: NonZeroU32::MAX,
            at: end,
            purpose: Purpose::InsertSample,
            frame: vec![FrameRef { id: u32::MAX }; MAX_FRAMES],
            reveal: true,
            expected: Some(Target {
                origin: most,
                keys: [most; 7],
                spot: end,
                within: end,
                state: most,
                flags: u16::MAX,
                context: Some(context),
                offset: i16::MIN,
                anchor: Some(ScrollAnchor {
                    key: most,
                    item: u16::MAX,
                    viewport: u16::MAX,
                }),
            }),
        };
        // It travels as a string in a message with a few words of its own.
        let size = serde_json::to_string(&probe.brief_expression())
            .unwrap()
            .len();
        assert!(size < 65_536 - 400, "{size}");
        // Only whole lines are left out, and a comment never hides the next.
        assert!(!TARGET_SCRIPT.contains("/*") && compact().starts_with("const mellowWords"));
        for line in TARGET_SCRIPT.lines().map(str::trim) {
            assert!(line.starts_with("//") || !line.contains(" // "), "{line}");
            assert!(line.starts_with("//") || compact().contains(line), "{line}");
        }
    }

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
