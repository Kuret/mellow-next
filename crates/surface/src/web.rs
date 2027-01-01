//! Typed browser traffic. The shell can request navigation, never evaluate code.
//! Reject malformed helper packets before exposing them to a UI or a sync writer.
use super::{Frame, InspectorEvent};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

/// Both halves must speak this browser protocol. The packager checks this
/// exact marker in the release binaries before it distributes them.
pub const WEB_PROTOCOL: &str = "MellowNext-Web-v34";

/// One view per comparison pane, or a multiplexed Space process.
pub fn ladybird_protocol(profile: bool) -> String {
    if profile {
        format!("{WEB_PROTOCOL}-ladybird-session-2")
    } else {
        format!("{WEB_PROTOCOL}-ladybird-view-2")
    }
}

/// Keep GTK input, profile, inspector and screen reader support in sync
/// with the optional WebKit helper.
#[cfg(target_os = "linux")]
pub fn webkit_protocol() -> String {
    format!("{WEB_PROTOCOL}-webkit-v6")
}

/// Leave room for Chromium's Default directory, its subdirectories and
/// SQLite sidecars in code paths that still use legacy Win32 APIs.
#[cfg(windows)]
pub fn check_windows_chromium_root(path: &std::path::Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    ensure!(
        path.as_os_str().encode_wide().count() <= 210,
        "The Windows path to the Chromium profile is too long. Use a shorter data folder."
    );
    Ok(())
}

pub const MAX_PACKET: usize = 96 * 1024;
pub const MAX_TEXT: usize = 12 * 1024;

pub fn web_url(url: &str) -> bool {
    mellow_address::parse_web(url).is_some()
}

/// Reject script, file and privileged schemes. Embedded frames may also
/// load locally generated resources. Chromium enforces their origin policy.
pub fn web_resource(url: &str, main: bool, shield: bool) -> bool {
    if main {
        return web_url(url);
    }
    if url.starts_with("data:")
        || url.starts_with("blob:")
        || matches!(url, "about:blank" | "about:srcdoc")
    {
        return true;
    }
    url::Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https" | "ws" | "wss")
            && u.username().is_empty()
            && u.password().is_none()
            && u.has_host()
            && !(shield && u.domain().is_some_and(mellow_address::blocked_host))
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Edit {
    Cut,
    Copy,
    SelectAll,
    Undo,
    Redo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Pointer {
    Default,
    Hand,
    Text,
    Cross,
    Grab,
    Grabbing,
    Horizontal,
    Vertical,
    Forbidden,
}

/// Retired with the extension protocol in WP12.
/// Fixed extension pages only. The shell can never pass an arbitrary
/// privileged URL, path, addon ID or script through this interface.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BlockerPanel {
    #[default]
    Closed,
    Controls,
    Dashboard,
    Logger,
}

/// One input of a linked pane. See [`super::Control::Bound`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Step {
    Motion(f64, f64),
    Scroll(f64, f64),
    /// The same as a wheel says it. See [`super::Input::Wheel`].
    Wheel(f64, f64),
    Act(WebAction),
}

impl Step {
    pub fn valid(&self) -> bool {
        match self {
            Self::Motion(x, y) | Self::Scroll(x, y) | Self::Wheel(x, y) => {
                x.is_finite() && y.is_finite()
            }
            Self::Act(action) => {
                action.valid()
                    && (action.keyboard_input()
                        || matches!(action, WebAction::Click { .. } | WebAction::Focus(true)))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WebAction {
    Load(String),
    /// Confirm one stopped address for this navigation only.
    OpenStopped(String),
    Back,
    Forward,
    Stop,
    /// Leave content fullscreen. Only a trusted user action in a page can enter it.
    ExitFullscreen,
    Reload {
        fresh: bool,
    },
    Focus(bool),
    /// A positive, view-local subscription token or zero to stop reporting.
    Accessibility(u32),
    /// Focus a published control, or invoke its current default action.
    Assist {
        generation: u32,
        id: u32,
        activate: bool,
    },
    /// Percent of standard page scale.
    Zoom(u16),
    /// Legacy extension protocol. Remove in WP12 after the adapters migrate.
    Shield(bool),
    /// Silence this view without changing playback or the shared tab.
    Mute(bool),
    /// Legacy extension protocol. Remove in WP12 after the adapters migrate.
    Blocker(BlockerPanel),
    /// Determine the DOM target of a locally supplied comparison gesture.
    Compare(super::compare::Probe),
    Find {
        text: String,
        forward: bool,
        next: bool,
    },
    Key {
        code: u16,
        modifiers: u32,
        text: String,
        down: bool,
    },
    Text(String),
    /// UTF-16 offsets relative to this preedit. Continuations and final
    /// commits must never start a transaction in a different control.
    Compose {
        text: String,
        start: u32,
        end: u32,
        initial: bool,
    },
    CommitComposition(String),
    FinishComposition,
    CancelComposition,
    /// A clipboard action is distinct from typed input in an engine toolbox.
    Paste(String),
    Click {
        button: Button,
        down: bool,
        count: u8,
        modifiers: u32,
    },
    Leave,
    Edit(Edit),
}

impl WebAction {
    /// Only these actions can deliver text, key events or edit commands.
    /// CancelComposition must also work after focus has moved.
    pub fn keyboard_input(&self) -> bool {
        matches!(
            self,
            Self::Key { .. }
                | Self::Text(_)
                | Self::Paste(_)
                | Self::Compose { .. }
                | Self::CommitComposition(_)
                | Self::FinishComposition
                | Self::Edit(_)
        )
    }

    /// GTK handles these on a separate channel from native seat events.
    #[cfg(target_os = "linux")]
    pub fn edits_selection(&self) -> bool {
        matches!(
            self,
            Self::Focus(false)
                | Self::Text(_)
                | Self::Paste(_)
                | Self::Compose { .. }
                | Self::CommitComposition(_)
                | Self::FinishComposition
                | Self::CancelComposition
                | Self::Edit(_)
        )
    }
}

/// The IME selects complete code points. A boundary inside a surrogate
/// pair would make the engine address a different selection.
fn composition_range(text: &str, start: u32, end: u32) -> bool {
    if text.is_empty() || text.len() > MAX_TEXT || start > end {
        return false;
    }
    let mut offset = 0;
    let mut seen = start == 0;
    if end == 0 {
        return true;
    }
    for ch in text.chars() {
        offset += ch.len_utf16() as u32;
        seen |= start == offset;
        if offset >= end {
            return seen && offset == end;
        }
    }
    false
}

impl WebAction {
    pub fn valid(&self) -> bool {
        match self {
            Self::Load(url) | Self::OpenStopped(url) => web_url(url),
            Self::Zoom(n) => (25..=500).contains(n),
            Self::Assist { generation, id, .. } => *generation != 0 && *id != 0,
            Self::Find { text, .. } => text.len() <= 1024,
            Self::Key {
                code,
                text,
                modifiers,
                ..
            } => *code <= 255 && *modifiers < 512 && text.len() <= 64,
            Self::Click {
                count, modifiers, ..
            } => (1..=3).contains(count) && *modifiers < 512,
            Self::Compose {
                text, start, end, ..
            } => composition_range(text, *start, *end),
            Self::CommitComposition(text) => !text.is_empty() && text.len() <= MAX_TEXT,
            Self::Text(text) | Self::Paste(text) => text.len() <= MAX_TEXT,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WebEvent {
    /// Sent only after the generation is installed and passes its self-check.
    RulesApplied(u64),
    /// Reports belong to the last committed main document on this ordered
    /// stream. On Address with same_document=false, clear the total and rows.
    /// Discard late reports from the old document at the sender. Send the new
    /// totals after Address even when zero. Same-document moves keep counts.
    /// Send at most four reports per second. The receiver replaces blocked
    /// with the document total and upserts only the changed rows in recent
    /// (capped by the protocol). Missing rows have not been reset.
    Filtering {
        enabled: bool,
        blocked: u32,
        recent: Vec<super::Hit>,
    },
    /// Main navigation stopped before commit. No Address follows for this
    /// attempt. Keep the previous address until a navigation commits, including
    /// one the owner confirms via OpenStopped.
    Stopped {
        url: String,
    },
    Accessibility(super::PageSemantics),
    Capture(super::CaptureEvent),
    Dialog(super::DialogEvent),
    Upload(super::UploadEvent),
    Download(super::DownloadEvent),
    Version(String),
    /// Renderer-confirmed DOM fullscreen, never a request to change a saved split.
    Fullscreen(bool),
    /// Effective muting also includes a hidden view. Never turn this
    /// temporary state into a user preference when the tab becomes visible.
    Sound {
        requested: bool,
        hidden: bool,
        muted: bool,
    },
    Pulse(std::num::NonZeroU32),
    /// A local process hint. The supervisor must verify ownership in the OS.
    RendererProcess(std::num::NonZeroU32),
    Compared(super::compare::Reply),
    /// Input tied to this answer was held back. A document it was meant for
    /// is gone.
    Dropped(std::num::NonZeroU32),
    Inspector(u32, InspectorEvent),
    /// Do not promote a form submission to a bookmark or replay it on a peer.
    Address {
        url: String,
        share: bool,
        same_document: bool,
    },
    Title {
        url: String,
        title: String,
    },
    Loading {
        running: bool,
        back: bool,
        forward: bool,
    },
    Failure {
        url: String,
        code: i32,
    },
    Open {
        url: String,
        background: bool,
    },
    Hover(String),
    Cursor(Pointer),
    /// A blank top-level hit at a physical press, in ten-thousandths of the viewport.
    WindowGrip {
        x: u16,
        y: u16,
    },
    Icon {
        url: String,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    },
    Matches {
        index: u32,
        total: u32,
    },
    Context {
        x: i32,
        y: i32,
        link: String,
        editable: bool,
        selection: bool,
    },
    Selection(String),
    /// Local candidate window anchor, in view coordinates. No page text.
    CompositionBounds {
        x: u32,
        y: u32,
        height: u32,
    },
    /// Legacy extension protocol. Remove in WP12 after the adapters migrate.
    Blocked,
    Edited,
    /// Legacy extension protocol. Remove in WP12 after the adapters migrate.
    Protection {
        enabled: bool,
        badge: String,
        panel: BlockerPanel,
    },
    Refused,
    /// This view's current top-level input, or None after it loses focus.
    /// An opaque generation contains no field name, type, value or selector.
    SignInField(Option<std::num::NonZeroU32>),
    /// The intended editor could not be confirmed, so input was withheld.
    InputInterrupted,
}
impl WebEvent {
    pub fn valid(&self) -> bool {
        match self {
            Self::Accessibility(tree) => tree.valid(),
            Self::Capture(event) => event.valid(),
            Self::Dialog(event) => event.valid(),
            Self::Upload(event) => event.valid(),
            Self::Download(event) => event.valid(),
            Self::Filtering { recent, .. } => {
                recent.len() <= 20
                    && recent.iter().all(|hit| {
                        hit.count > 0 && mellow_address::filtering::valid_host(&hit.host, true)
                    })
            }
            Self::Stopped { url }
            | Self::Address { url, .. }
            | Self::Open { url, .. }
            | Self::Failure { url, .. } => web_url(url),
            Self::WindowGrip { x, y } => *x <= 10000 && *y <= 1000,
            Self::Hover(url) | Self::Context { link: url, .. } => url.is_empty() || web_url(url),
            Self::Version(v) => {
                v.len() <= 40
                    && (2..=4).contains(&v.split('.').count())
                    && v.split('.')
                        .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            }
            Self::Inspector(id, _) => *id != 0,
            Self::CompositionBounds { x, y, height } => {
                *x < 16384 && *y < 16384 && (1..=16384).contains(height)
            }
            Self::Selection(text) => text.len() <= MAX_TEXT,
            Self::Protection { badge, .. } => {
                badge.len() <= 12
                    && badge
                        .bytes()
                        .all(|c| c.is_ascii_digit() || b" kKM.>+,".contains(&c))
            }
            Self::Title { url, title } => {
                web_url(url)
                    && title.len() <= 1024
                    && !title.chars().any(mellow_address::unsafe_text)
            }
            Self::Icon {
                url,
                width,
                height,
                bgra,
            } => {
                web_url(url)
                    && (1..=64).contains(width)
                    && (1..=64).contains(height)
                    && bgra.len() == (*width * *height * 4) as usize
            }
            _ => true,
        }
    }
}

pub enum Packet {
    Forms(crate::forms::Event),
    /// Response to Prepare. No view exists yet.
    Prepared,
    Pixels(Frame),
    /// The matching view ID and its one-use descriptor have already been
    /// queued on the private command socket. Never sent to a pipe-only host.
    #[cfg(target_os = "linux")]
    Texture,
    /// A WebKit input request finished. False withholds the next native input.
    #[cfg(target_os = "linux")]
    EditHandled(bool),
    /// The active Gecko document painted after a native viewport change.
    #[cfg(target_os = "linux")]
    GeckoPainted(std::num::NonZeroU32),
    #[cfg(target_os = "windows")]
    Direct3D(crate::direct3d::Offer),
    Event(WebEvent),
}
impl Packet {
    pub fn read(reader: &mut impl Read) -> Result<Self> {
        let mut signature = [0; 4];
        reader.read_exact(&mut signature)?;
        match &signature {
            b"MLP1" => Ok(Self::Prepared),
            b"MLF1" => Ok(Self::Forms(crate::forms::Event::read(reader)?)),
            #[cfg(target_os = "linux")]
            b"MLD1" => Ok(Self::Texture),
            #[cfg(target_os = "linux")]
            b"MLR1" => {
                let mut bytes = [0; 4];
                reader.read_exact(&mut bytes)?;
                let ticket = std::num::NonZeroU32::new(u32::from_le_bytes(bytes))
                    .ok_or_else(|| anyhow::anyhow!("Invalid Gecko resize ticket."))?;
                Ok(Self::GeckoPainted(ticket))
            }
            #[cfg(target_os = "linux")]
            b"MLK1" => Ok(Self::EditHandled(true)),
            #[cfg(target_os = "linux")]
            b"MLK0" => Ok(Self::EditHandled(false)),
            #[cfg(target_os = "windows")]
            b"MLT1" => Ok(Self::Direct3D(crate::direct3d::Offer::read(reader)?)),
            b"MLW1" | b"MLW2" => Ok(Self::Pixels(Frame::read(
                &mut signature.as_slice().chain(reader),
            )?)),
            b"MLE1" => {
                let mut length = [0; 4];
                reader.read_exact(&mut length)?;
                let len = u32::from_le_bytes(length) as usize;
                ensure!(len <= MAX_PACKET, "Oversized browser event.");
                let mut bytes = vec![0; len];
                reader.read_exact(&mut bytes)?;
                let event: WebEvent = serde_json::from_slice(&bytes)?;
                ensure!(event.valid(), "Invalid browser event.");
                Ok(Self::Event(event))
            }
            _ => anyhow::bail!("Unknown packet version."),
        }
    }

    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        match self {
            Self::Forms(event) => {
                out.write_all(b"MLF1")?;
                event.write(out)
            }
            Self::Prepared => {
                out.write_all(b"MLP1")?;
                out.flush()?;
                Ok(())
            }
            Self::Pixels(frame) => frame.write(out),
            #[cfg(target_os = "windows")]
            Self::Direct3D(offer) => {
                out.write_all(b"MLT1")?;
                offer.write(out)?;
                out.flush()?;
                Ok(())
            }
            #[cfg(target_os = "linux")]
            Self::Texture => {
                out.write_all(b"MLD1")?;
                out.flush()?;
                Ok(())
            }
            #[cfg(target_os = "linux")]
            Self::GeckoPainted(ticket) => {
                out.write_all(b"MLR1")?;
                out.write_all(&ticket.get().to_le_bytes())?;
                out.flush()?;
                Ok(())
            }
            #[cfg(target_os = "linux")]
            Self::EditHandled(ready) => {
                out.write_all(if *ready { b"MLK1" } else { b"MLK0" })?;
                out.flush()?;
                Ok(())
            }
            Self::Event(event) => {
                ensure!(event.valid(), "Invalid browser event.");
                let packet = serde_json::to_vec(event)?;
                ensure!(packet.len() <= MAX_PACKET, "Oversized browser event.");
                out.write_all(b"MLE1")?;
                out.write_all(&(packet.len() as u32).to_le_bytes())?;
                out.write_all(&packet)?;
                out.flush()?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;
    #[test]
    fn only_ordinary_web_destinations_can_enter_the_tab_list() {
        for url in [
            "file:///etc/hosts",
            "javascript:alert(1)",
            "chrome://version",
            "https://a@b.test",
            "custom:download",
        ] {
            assert!(!web_resource(url, true, false));
            assert!(!web_resource(url, false, false));
            assert!(
                !WebEvent::Open {
                    url: url.into(),
                    background: true
                }
                .valid()
            );
        }
        for u in [
            "blob:https://mellow.test/id",
            "data:image/png;base64,ab",
            "about:blank",
            "wss://mellow.test",
        ] {
            assert!(web_resource(u, false, true));
            assert!(!web_resource(u, true, true));
        }
        assert!(web_resource("https://ads.doubleclick.net/", true, true));
        assert!(!web_resource("https://ads.doubleclick.net/", false, true));
        assert!(web_resource("https://ads.doubleclick.net/", false, false));
        assert!(web_resource("https://mellow.test/ads/banner", false, true));
    }

    #[test]
    fn composition_cannot_split_a_character_or_select_surrounding_page_text() {
        let mark = |text: &str, start, end| {
            WebAction::Compose {
                text: text.into(),
                start,
                end,
                initial: true,
            }
            .valid()
        };
        for (start, end) in [(0, 0), (0, 1), (1, 3), (3, 4), (4, 4)] {
            assert!(mark("中🏞文", start, end));
        }
        for (start, end) in [(1, 2), (2, 4), (2, 2), (3, 1), (4, 5), (0, u32::MAX)] {
            assert!(!mark("中🏞文", start, end));
        }
        assert!(!mark("", 0, 0));
        assert!(!mark(&"水".repeat(MAX_TEXT), 0, 1));
        assert!(!WebAction::CommitComposition(String::new()).valid());
        assert!(!WebAction::CommitComposition("水".repeat(MAX_TEXT)).valid());
        assert!(
            !WebEvent::CompositionBounds {
                x: u32::MAX,
                y: 0,
                height: 2
            }
            .valid()
        );
    }

    #[test]
    fn can_mix_navigation_events_with_frames_without_unbounded_allocation() {
        let size = Size::new(200, 150);
        let mut bytes = Vec::new();
        let event = WebEvent::Title {
            url: "https://mellow.test/".into(),
            title: "Éire 🏔".into(),
        };
        Packet::Event(event.clone()).write(&mut bytes).unwrap();
        Packet::Pixels(Frame {
            size,
            pixels: vec![0; 120000],
        })
        .write(&mut bytes)
        .unwrap();
        let mut cursor = bytes.as_slice();
        assert!(matches!(Packet::read(&mut cursor).unwrap(),Packet::Event(other) if other==event));
        assert!(matches!(Packet::read(&mut cursor).unwrap(),Packet::Pixels(p) if p.size==size));
        assert!(cursor.is_empty());
        assert!(Packet::read(&mut &b"MLE1\xff\xff\xff\xff"[..]).is_err());
        let invalid = WebEvent::Icon {
            url: "https://test.local/".into(),
            width: u32::MAX,
            height: 32,
            bgra: vec![],
        };
        assert!(Packet::Event(invalid).write(&mut bytes).is_err());
        assert!(
            super::super::Control::read(&mut &b"{\"Web\":{\"Load\":\"file:///etc\"}}\n"[..])
                .is_err()
        );
        assert!(WebEvent::Version("158.0.8127.108".into()).valid());
        for v in ["9", "1.2\n", "1..3", "Gecko 161", "1.2.3.4.5"] {
            assert!(!WebEvent::Version(v.into()).valid());
        }
        assert!(!WebAction::Text("x".repeat(MAX_TEXT + 1)).valid());
        assert!(!WebAction::Paste("x".repeat(MAX_TEXT + 1)).valid());
        assert!(
            !WebEvent::Protection {
                enabled: true,
                panel: BlockerPanel::Controls,
                badge: "unexpected".into()
            }
            .valid()
        );
        assert!(
            super::super::Control::read(&mut &b"{\"Web\":{\"Blocker\":\"about:config\"}}\n"[..])
                .is_err()
        );
    }
}
