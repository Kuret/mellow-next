//! Private per-pane IPC for desktop rendering. This crate has
//! no dependency on the browser model, sync credentials or profile files.
mod accessibility;
mod capture;
mod dialog;
#[cfg(target_os = "windows")]
pub mod direct3d;
mod download;
#[cfg(target_os = "linux")]
pub mod graphics;
mod inspector;
mod profile;
mod rules;
mod scheme;
mod upload;
mod web;
pub use accessibility::*;
use anyhow::{Result, ensure};
pub use capture::*;
pub use dialog::*;
pub use download::*;
pub use inspector::*;
pub use mellow_address::unsafe_text;
pub use mellow_compare as compare;
pub use mellow_forms as forms;
pub use profile::*;
pub use rules::*;
pub use scheme::*;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Write};
pub use upload::*;
use url::Url;
pub use web::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Size {
    width: u32,
    height: u32,
    // Binary fixed point keeps GPUI's fractional display scales exact on the wire.
    #[serde(default = "one")]
    scale: u32,
}

const fn one() -> u32 {
    1024
}

impl Size {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.clamp(160, 4096),
            height: height.clamp(120, 2560),
            scale: one(),
        }
    }

    /// The viewport and all input positions remain in logical pixels.
    /// Bound the backing buffer before starting the renderer, even for a
    /// small window moved to a very dense screen.
    pub fn scaled(self, requested: f32) -> Self {
        let scale = (requested * one() as f32).round() as u32;
        let maximum = (4096 * one() / self.width)
            .min(2560 * one() / self.height)
            .min(4 * one());
        Self {
            scale: scale.clamp(one(), maximum),
            ..self
        }
    }

    pub fn factor(self) -> f32 {
        self.scale as f32 / one() as f32
    }

    fn valid(self) -> bool {
        Self::new(self.width, self.height).scaled(self.factor()) == self
    }

    pub fn pixels(self) -> Self {
        Self::new(
            (self.width * self.scale).div_ceil(one()),
            (self.height * self.scale).div_ceil(one()),
        )
    }

    /// CEF can round a fractional extent in either direction. A frame from
    /// a previous display scale must never stretch to fit the new view.
    pub fn accepts(self, frame: Self) -> bool {
        let axis = |logical: u32, actual: u32| {
            let exact = logical * self.scale;
            actual == exact / one() || actual == exact.div_ceil(one())
        };
        frame.scale == one() && axis(self.width, frame.width) && axis(self.height, frame.height)
    }
    pub fn pair(self) -> (i32, i32) {
        (self.width as i32, self.height as i32)
    }
    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }
}

/// Little-endian ARGB8888 buffers. Pixels never leave this host.
pub struct Frame {
    pub size: Size,
    pub pixels: Vec<u8>,
}
/// An image delivered by a local engine. Only a supervised helper can
/// negotiate a GPU path, never a remote device.
pub enum Surface {
    Pixels(Frame),
    #[cfg(target_os = "linux")]
    Texture(graphics::DmaBuffer),
    #[cfg(target_os = "windows")]
    Texture(direct3d::SharedImage),
}

impl Surface {
    pub fn size(&self) -> Size {
        match self {
            Self::Pixels(f) => f.size,
            #[cfg(target_os = "linux")]
            Self::Texture(f) => f.layout().size,
            #[cfg(target_os = "windows")]
            Self::Texture(f) => f.size(),
        }
    }

    pub fn into_frame(self) -> Result<Frame> {
        match self {
            Self::Pixels(f) => Ok(f),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Self::Texture(f) => f.readback(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Input {
    Motion(f64, f64),
    Button(u32, bool),
    /// A touchpad or another device that already moves in small steps.
    Scroll(f64, f64),
    /// The same distance from a mouse wheel, one jump for each notch. Gecko
    /// animates this itself. Only its helper knows the message.
    Wheel(f64, f64),
    /// Linux evdev code, before the XKB offset.
    Key(u32, bool),
    Resize(Size),
}

impl Input {
    /// Chromium animates any distance, so the other helpers need no hint.
    pub fn without_wheel(self) -> Self {
        match self {
            Self::Wheel(x, y) => Self::Scroll(x, y),
            other => other,
        }
    }
}

pub fn validate(url: &str) -> Result<()> {
    let parsed = Url::parse(url)?;
    ensure!(
        parsed.scheme() == "http"
            && parsed.host_str() == Some("127.0.0.1")
            && parsed.port().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.path().starts_with("/case/")
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "Only local engine checks are available."
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Control {
    /// Standalone helpers receive this before Load. Updates affect new documents only.
    Rules(RulesUpdate),
    Input(Input),
    Web(WebAction),
    /// Recheck the focused input in the helper at dispatch time.
    SignIn {
        field: std::num::NonZeroU32,
        action: WebAction,
    },
    /// Input for the documents that gave this answer, and for no other. The
    /// helper checks that they are all still there, and that none of them is
    /// about to be replaced, right before it passes the input on.
    Bound {
        answer: std::num::NonZeroU32,
        steps: Vec<Step>,
    },
    Capture(CaptureCommand),
    Dialog(DialogReply),
    Upload(UploadReply),
    Download(DownloadCommand),
    Inspector(u32, InspectorCommand),
    /// Check the document thread too, unless the debugger can be pausing it.
    Pulse {
        id: std::num::NonZeroU32,
        document: bool,
        /// Only the local engine checks request a process ID. Older helpers
        /// ignore this field and still reply to the ordinary heartbeat.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        renderer: bool,
    },
    Freeze(bool),
    /// The operating system switched between light and dark.
    ColorScheme(ColorScheme),
    Close,
}

/// Host-to-helper JSON line, including routing metadata and the newline.
/// The smaller MAX_PACKET limit still applies to helper events.
pub const MAX_COMMAND: usize = MAX_RULES_UPDATE + 1024;

fn write_command(value: &impl Serialize, out: &mut impl Write) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() < MAX_COMMAND, "Oversized host command.");
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn read_command<T: serde::de::DeserializeOwned>(input: &mut impl BufRead) -> Result<T> {
    let mut line = Vec::new();
    (&mut *input)
        .take(MAX_COMMAND as u64 + 1)
        .read_until(b'\n', &mut line)?;
    ensure!(
        line.len() <= MAX_COMMAND && line.last() == Some(&b'\n'),
        "Missing or oversized host command."
    );
    Ok(serde_json::from_slice(&line)?)
}

impl Control {
    #[cfg(target_os = "linux")]
    pub fn write_gecko_resize(
        &self,
        ticket: std::num::NonZeroU32,
        out: &mut impl Write,
    ) -> Result<()> {
        self.validate()?;
        ensure!(
            matches!(self, Self::Input(Input::Resize(_))),
            "Expected a resize command."
        );
        let mut message = serde_json::to_value(self)?;
        message["Input"]["Resize"]["resizeTicket"] = ticket.get().into();
        write_command(&message, out)
    }

    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        if matches!(self, Self::Rules(_)) {
            self.validate()?;
        }
        write_command(self, out)
    }

    pub fn read(input: &mut impl BufRead) -> Result<Self> {
        let message: Self = read_command(input)?;
        message.validate()?;
        Ok(message)
    }

    fn validate(&self) -> Result<()> {
        if let Self::Rules(update) = self {
            ensure!(update.valid(), "Invalid filter rules.");
        }
        if let Self::Pulse {
            renderer: true,
            document,
            ..
        } = self
        {
            ensure!(*document, "Only a document can identify its renderer.");
        }
        if let Self::Input(Input::Resize(s)) = self {
            ensure!(s.valid(), "Invalid viewport.");
        }
        if let Self::Inspector(id, action) = self {
            ensure!(*id != 0 && action.valid(), "Invalid inspector action.");
        }
        if let Self::Upload(reply) = self {
            ensure!(reply.valid(), "Invalid file selection.");
        }
        if let Self::Capture(command) = self {
            ensure!(command.valid(), "Invalid capture command.");
        }
        if let Self::Dialog(reply) = self {
            ensure!(reply.valid(), "Invalid page dialog reply.");
        }
        if let Self::SignIn { action, .. } = self {
            ensure!(
                action.keyboard_input() && action.valid(),
                "Invalid sign-in input."
            );
        }
        if let Self::Bound { steps, .. } = self {
            ensure!(
                steps.len() <= 4 && steps.iter().all(Step::valid),
                "Invalid linked input."
            );
        }
        if let Self::Web(action) = self {
            ensure!(action.valid(), "Invalid web action.");
        }
        Ok(())
    }
}

impl Frame {
    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        ensure!(
            self.size.scale == one()
                && self.pixels.len() == (self.size.width * self.size.height * 4) as usize,
            "Wrong frame length."
        );
        out.write_all(b"MLW1")?;
        out.write_all(&self.size.width.to_le_bytes())?;
        out.write_all(&self.size.height.to_le_bytes())?;
        out.write_all(&self.pixels)?;
        out.flush()?;
        Ok(())
    }

    pub fn read(reader: &mut impl Read) -> Result<Self> {
        let mut header = [0; 12];
        reader.read_exact(&mut header)?;
        // A browser canvas puts red first.
        let canvas = &header[..4] == b"MLW2";
        ensure!(canvas || &header[..4] == b"MLW1", "Unknown frame version.");
        let width = u32::from_le_bytes(header[4..8].try_into()?);
        let height = u32::from_le_bytes(header[8..].try_into()?);
        let size = Size::new(width, height);
        ensure!(
            size.width == width && size.height == height,
            "Invalid frame size."
        );
        let mut pixels = vec![0; (width * height * 4) as usize];
        reader.read_exact(&mut pixels)?;
        if canvas {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(Self { size, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_loopback_case_url_can_reach_an_engine_process() {
        assert!(validate("http://127.0.0.1:7777/case/id/ordinary").is_ok());
        for url in [
            "https://example.com/case/id",
            "file:///etc/hosts",
            "http://127.0.0.1:2222/",
            "http://127.0.0.1:2222/case/../../admin",
            "http://a@127.0.0.1:8888/case/id",
            "http://127.0.0.1:8888/case/id?dest=example.org",
        ] {
            assert!(validate(url).is_err());
        }
    }

    #[test]
    fn scale_preserves_logical_coordinates_but_caps_physical_storage() {
        let a = Size::new(875, 611).scaled(1.25);
        assert_eq!(a.pair(), (875, 611));
        assert_eq!(a.pixels(), Size::new(1094, 764));
        assert!(a.accepts(Size::new(1093, 764)));
        assert!(!a.accepts(Size::new(875, 611)));
        assert!(!a.accepts(Size::new(1092, 764)));
        for scale in [0., 1.0, 1.25, 1.5, 2., 4., f32::NAN, f32::INFINITY] {
            for width in [0, 160, 301, 800, 1025, 2005, 3841, 4096, u32::MAX] {
                let viewport = Size::new(width, 1965).scaled(scale);
                assert!(viewport.accepts(viewport.pixels()));
                let mut bytes = Vec::new();
                let command = Control::Input(Input::Resize(viewport));
                command.write(&mut bytes).unwrap();
                assert_eq!(Control::read(&mut bytes.as_slice()).unwrap(), command);
            }
        }
        let invalid = b"{\"Input\":{\"Resize\":{\"width\":2048,\"height\":1440,\"scale\":4096}}}\n";
        assert!(Control::read(&mut invalid.as_slice()).is_err());
    }

    #[test]
    fn sign_in_is_only_for_valid_input_to_a_known_field() {
        let field = std::num::NonZeroU32::new(1).unwrap();
        let decode = |action| {
            let mut bytes = vec![];
            Control::SignIn { field, action }.write(&mut bytes).unwrap();
            Control::read(&mut bytes.as_slice())
        };
        assert_eq!(
            decode(WebAction::Text("sample".into())).unwrap(),
            Control::SignIn {
                field,
                action: WebAction::Text("sample".into())
            }
        );
        assert!(decode(WebAction::Load("https://example.test/".into())).is_err());
        assert!(decode(WebAction::Paste("x".repeat(MAX_TEXT + 1))).is_err());
        assert!(decode(WebAction::CancelComposition).is_err());
        let invalid = br#"{"SignIn":{"field":0,"action":{"Text":"sample"}}}
"#;
        assert!(Control::read(&mut invalid.as_slice()).is_err());
    }

    #[test]
    fn bounded_streams_round_trip_and_reject_partial_data() {
        let size = Size::new(340, 271);
        let frame = Frame {
            size,
            pixels: vec![0x31; 340 * 271 * 4],
        };
        let mut bytes = Vec::new();
        frame.write(&mut bytes).unwrap();
        let recovered = Frame::read(&mut bytes.as_slice()).unwrap();
        assert_eq!(frame.pixels, recovered.pixels);
        assert!(Frame::read(&mut &bytes[..100]).is_err());
        let mut canvas = bytes.clone();
        canvas[3] = b'2';
        canvas[12..20].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let recovered = Frame::read(&mut canvas.as_slice()).unwrap();
        assert_eq!(recovered.pixels[..8], [3, 2, 1, 4, 7, 6, 5, 8]);
        bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Frame::read(&mut bytes.as_slice()).is_err());
        let ordinary = b"{\"Pulse\":{\"id\":1,\"document\":true}}\n";
        let mut bytes = Vec::new();
        Control::read(&mut &ordinary[..])
            .unwrap()
            .write(&mut bytes)
            .unwrap();
        assert_eq!(bytes, ordinary);
        let mut records = Vec::new();
        let items = [
            Control::Input(Input::Motion(1.5, 4.0)),
            Control::Freeze(false),
            Control::Pulse {
                id: std::num::NonZeroU32::MAX,
                document: true,
                renderer: false,
            },
            Control::Pulse {
                id: std::num::NonZeroU32::MIN,
                document: true,
                renderer: true,
            },
            Control::Input(Input::Resize(size)),
            Control::Close,
        ];
        for action in &items {
            action.write(&mut records).unwrap();
        }
        let mut lines = records.as_slice();
        for action in items {
            assert_eq!(Control::read(&mut lines).unwrap(), action);
        }
        assert!(Control::read(&mut lines).is_err());
        assert!(Control::read(&mut &[b'a'; 258][..]).is_err());
    }
}

/// Only adapters implementing the private channel use this reader.
/// Route zero is reserved for standalone views.
pub enum Incoming<T> {
    Ordinary(T),
    Forms(Option<ViewId>, forms::Command),
}

impl<T> Incoming<T> {
    pub fn read<R: BufRead>(
        input: &mut R,
        ordinary: impl FnOnce(&mut R) -> Result<T>,
    ) -> Result<Self> {
        if input.fill_buf()?.first() != Some(&b'M') {
            return ordinary(input).map(Self::Ordinary);
        }
        let mut header = [0; 8];
        input.read_exact(&mut header)?;
        ensure!(&header[..4] == b"MLF1", "Invalid form protocol.");
        let route = ViewId::new(u32::from_le_bytes(header[4..].try_into()?));
        Ok(Self::Forms(route, forms::Command::read(input)?))
    }
}

pub fn write_forms(
    out: &mut impl Write,
    route: Option<ViewId>,
    command: forms::Command,
) -> Result<()> {
    ensure!(command.valid(), "Invalid form command.");
    out.write_all(b"MLF1")?;
    out.write_all(&route.map_or(0, ViewId::get).to_le_bytes())?;
    command.write(out)
}

#[cfg(test)]
mod private_tests {
    use super::*;
    #[test]
    fn only_a_private_reader_can_consume_a_routed_transfer() -> Result<()> {
        let mut bytes = vec![];
        let route = ViewId::new(72);
        write_forms(&mut bytes, route, forms::Command::Take { ticket: 5 })?;
        ProfileCommand::Shutdown.write(&mut bytes)?;
        assert!(ProfileCommand::read(&mut &bytes[..]).is_err());
        let mut input = &bytes[..];
        assert!(
            matches!(Incoming::read(&mut input,ProfileCommand::read)?,Incoming::Forms(id,forms::Command::Take{ticket:5}) if id==route)
        );
        assert_eq!(ProfileCommand::read(&mut input)?, ProfileCommand::Shutdown);
        let mut bytes = vec![];
        ProfileReply {
            id: route.unwrap(),
            packet: Some(Packet::Forms(forms::Event::Values {
                ticket: 5,
                values: vec![(
                    forms::Role::Username,
                    forms::Secret::new(b"fixture".to_vec())?,
                )],
            })),
        }
        .write(&mut bytes)?;
        assert!(
            matches!(ProfileReply::read(&mut &bytes[..])?,Some(ProfileReply{id,packet:Some(Packet::Forms(forms::Event::Values{ticket:5,..}))}) if Some(id)==route)
        );
        Ok(())
    }
}
