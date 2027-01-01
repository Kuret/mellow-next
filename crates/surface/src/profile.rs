//! Local routing inside one engine partition. Handles are monotonic within
//! the helper's lifetime and have no relationship to a synced tab ID.
use super::{ColorScheme, Control, Packet, Size, read_command, web_url, write_command};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Write};
use std::num::NonZeroU32;

pub type ViewId = NonZeroU32;

/// Limit retained policy contexts independently of the number of views.
pub const MAX_SPACE_KEYS: usize = 256;

// Exits before Chromium initialization. No page, message pipe or profile
// database needs to be opened to signal a failed compatibility check.
pub const CHROMIUM_PROFILE_NEWER: i32 = 224;
pub const CHROMIUM_PROFILE_UNVERIFIED: i32 = 225;

/// Compare the published numeric components. A shorter release, e.g.
/// Firefox 162.0, has implicit trailing zeros. Reject development suffixes
/// instead of guessing at their place in the stable release order.
pub fn engine_release(version: &str) -> Option<[u32; 4]> {
    let mut parts = [0; 4];
    let mut count = 0;
    for component in version.split('.') {
        if !component.as_bytes().iter().all(u8::is_ascii_digit) {
            return None;
        }
        *parts.get_mut(count)? = component.parse().ok()?;
        count += 1;
    }
    (count >= 2 && parts[0] != 0).then_some(parts)
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum ProfileCommand {
    /// Send before the first Prepare. Keep the old policy for existing documents.
    Rules(super::RulesUpdate),
    /// Install before Open for this opaque, profile-local key. Only views
    /// with this key acknowledge the generation, each on its own route.
    RulesFor {
        space: NonZeroU32,
        update: super::RulesUpdate,
    },
    /// Forget a retired key. Never reuse its number in this process.
    DropSpace(NonZeroU32),
    /// Ask the profile's UI thread to reply before disclosing a new address.
    /// This step alone must not create a view or initiate a request.
    Prepare(ViewId),
    Open {
        id: ViewId,
        /// Missing only for a single-Space profile. Never use the default
        /// policy if a named key has no successfully installed policy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<NonZeroU32>,
        size: Size,
        url: String,
        /// Legacy switch for unported adapters. Remove in WP12.
        shield: bool,
        /// Space override. None follows the overlay.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filtering: Option<bool>,
        /// A pane of a linked comparison. Only such a view may answer
        /// questions about its controls, and it has no developer tools.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        linked: bool,
    },
    Send {
        id: ViewId,
        command: Control,
    },
    /// GTK must confirm focus before switching between keyboard and pointer input.
    #[cfg(target_os = "linux")]
    SettleInput(ViewId),
    #[cfg(target_os = "windows")]
    Received(std::num::NonZeroU64),
    /// Applies to every open view and to each view opened later.
    ColorScheme(ColorScheme),
    Shutdown,
}

impl ProfileCommand {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Rules(update) | Self::RulesFor { update, .. } => {
                ensure!(update.valid(), "Invalid filter rules.")
            }
            Self::Open { url, size, .. } => {
                ensure!(size.valid() && web_url(url), "Invalid page request.");
            }
            Self::Send { command, .. } => command.validate()?,
            #[cfg(target_os = "linux")]
            Self::SettleInput(_) => {}
            #[cfg(target_os = "windows")]
            Self::Received(_) => {}
            Self::DropSpace(_) | Self::Prepare(_) | Self::ColorScheme(_) | Self::Shutdown => {}
        }
        Ok(())
    }

    pub fn read(from: &mut impl BufRead) -> Result<Self> {
        let message: Self = read_command(from)?;
        message.validate()?;
        Ok(message)
    }

    /// Extra routing metadata for native Gecko only. Readers without
    /// resize receipts must still see an ordinary, validated resize.
    #[cfg(target_os = "linux")]
    pub fn write_gecko_resize(&self, ticket: NonZeroU32, out: &mut impl Write) -> Result<()> {
        self.validate()?;
        ensure!(
            matches!(
                self,
                Self::Send {
                    command: Control::Input(super::Input::Resize(_)),
                    ..
                }
            ),
            "Expected a resize command."
        );
        let mut message = serde_json::to_value(self)?;
        message["Send"]["command"]["Input"]["Resize"]["resizeTicket"] = ticket.get().into();
        write_command(&message, out)
    }

    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        self.validate()?;
        write_command(self, out)
    }
}

/// Zero is reserved for a closed-view notice. An entire header and payload
/// must be written by a single writer, even with multiple concurrent paints.
pub struct ProfileReply {
    pub id: ViewId,
    pub packet: Option<Packet>,
}

impl ProfileReply {
    // A reply from the helper's UI thread is independent of the JS
    // renderer. A paused or busy document need not cost a login session.
    pub fn heartbeat(out: &mut impl Write) -> Result<()> {
        out.write_all(&[0; 8])?;
        out.flush()?;
        Ok(())
    }

    pub fn read(from: &mut impl Read) -> Result<Option<Self>> {
        let mut bytes = [0; 4];
        from.read_exact(&mut bytes)?;
        if let Some(id) = ViewId::new(u32::from_le_bytes(bytes)) {
            return Ok(Some(Self {
                id,
                packet: Some(Packet::read(from)?),
            }));
        }
        from.read_exact(&mut bytes)?;
        Ok(ViewId::new(u32::from_le_bytes(bytes)).map(|id| Self { id, packet: None }))
    }

    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        if self.packet.is_none() {
            out.write_all(&[0; 4])?;
        }
        out.write_all(&self.id.get().to_le_bytes())?;
        if let Some(packet) = &self.packet {
            packet.write(out)
        } else {
            out.flush()?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Frame, WebEvent};
    use std::io::Cursor;

    #[test]
    #[cfg(target_os = "linux")]
    fn resize_receipts_keep_the_route_outside_the_document() -> Result<()> {
        let id = ViewId::new(72).unwrap();
        let size = Size::new(1280, 720).scaled(1.5);
        let request = ProfileCommand::Send {
            id,
            command: Control::Input(super::super::Input::Resize(size)),
        };
        let mut bytes = vec![];
        let ticket = NonZeroU32::MAX;
        let standalone = Control::Input(super::super::Input::Resize(size));
        standalone.write_gecko_resize(ticket, &mut bytes)?;
        assert_eq!(Control::read(&mut bytes.as_slice())?, standalone);
        let wire: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert_eq!(wire["Input"]["Resize"]["resizeTicket"], ticket.get());
        bytes.clear();
        request.write_gecko_resize(ticket, &mut bytes)?;
        let routed: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert_eq!(routed["Send"]["command"], wire);
        assert_eq!(ProfileCommand::read(&mut bytes.as_slice())?, request);
        assert!(std::str::from_utf8(&bytes)?.contains(r#""resizeTicket":4294967295"#));
        bytes.clear();
        assert!(
            ProfileCommand::Prepare(id)
                .write_gecko_resize(ticket, &mut bytes)
                .is_err()
        );
        assert!(bytes.is_empty());
        ProfileReply {
            id,
            packet: Some(Packet::GeckoPainted(ticket)),
        }
        .write(&mut bytes)?;
        let reply = ProfileReply::read(&mut bytes.as_slice())?.unwrap();
        assert_eq!(reply.id, id);
        assert!(matches!(reply.packet, Some(Packet::GeckoPainted(n)) if n == ticket));
        assert!(Packet::read(&mut &b"MLR1\0\0\0\0"[..]).is_err());
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn input_barriers_preserve_the_target_and_decision() -> Result<()> {
        let id = ViewId::new(37).unwrap();
        let request = ProfileCommand::SettleInput(id);
        let mut bytes = vec![];
        request.write(&mut bytes)?;
        assert_eq!(ProfileCommand::read(&mut bytes.as_slice())?, request);
        for allowed in [true, false] {
            bytes.clear();
            ProfileReply {
                id,
                packet: Some(Packet::EditHandled(allowed)),
            }
            .write(&mut bytes)?;
            let reply = ProfileReply::read(&mut bytes.as_slice())?.unwrap();
            assert_eq!(reply.id, id);
            assert!(matches!(reply.packet, Some(Packet::EditHandled(actual)) if actual == allowed));
        }
        Ok(())
    }

    #[test]
    fn checking_a_profile_never_carries_the_destination() -> Result<()> {
        for id in [ViewId::MIN, ViewId::MAX] {
            let query = ProfileCommand::Prepare(id);
            let mut bytes = vec![];
            query.write(&mut bytes)?;
            assert_eq!(bytes, format!("{{\"Prepare\":{id}}}\n").as_bytes());
            assert_eq!(ProfileCommand::read(&mut bytes.as_slice())?, query);
            bytes.clear();
            ProfileReply {
                id,
                packet: Some(Packet::Prepared),
            }
            .write(&mut bytes)?;
            assert_eq!(&bytes[..4], &id.get().to_le_bytes());
            assert_eq!(&bytes[4..], b"MLP1");
            let reply = ProfileReply::read(&mut bytes.as_slice())?.unwrap();
            assert_eq!(reply.id, id);
            assert!(matches!(reply.packet, Some(Packet::Prepared)));
        }
        Ok(())
    }

    #[test]
    fn only_a_valid_web_request_can_create_a_view() {
        let mut bytes = vec![];
        let message = ProfileCommand::Open {
            id: ViewId::MAX,
            space: None,
            size: Size::new(211, 171).scaled(1.25),
            url: "https://site.test/a".into(),
            shield: true,
            filtering: None,
            linked: false,
        };
        message.write(&mut bytes).unwrap();
        assert_eq!(
            ProfileCommand::read(&mut bytes.as_slice()).unwrap(),
            message
        );
        let valid = String::from_utf8(bytes).unwrap();
        for bad in [
            valid.replace("4294967295", "0"),
            valid.replace("https://site.test/a", "file:///tmp/x"),
            valid.replace("https://site.test/a", "https://user@site.test/"),
            valid.replace("211", "90000"),
            valid.replace("1280", "12000"),
            valid.trim_end().to_owned(),
        ] {
            assert_ne!(valid, bad);
            assert!(ProfileCommand::read(&mut bad.as_bytes()).is_err());
        }
        assert!(
            ProfileCommand::read(
                &mut br#"{"Send":{"id":1,"command":{"Inspector":[0,"Close"]}}}
"#
                .as_slice()
            )
            .is_err()
        );
    }

    #[test]
    fn release_numbers_compare_components_instead_of_strings() {
        let v = |value| engine_release(value).unwrap();
        assert_eq!(v("162.0"), v("162.0.0"));
        assert!(v("162.0.9") < v("162.0.10"));
        assert!(v("158.0.8127.89") < v("158.0.8127.108"));
        assert!(v("162.1") > v("162.0.99"));
        for invalid in [
            "",
            "0.1",
            "1",
            "1.2.",
            "1..2",
            "1.2.3.4.5",
            "+1.2",
            "1.2a",
            "1.2\n",
            "162.0.4294967296",
        ] {
            assert!(engine_release(invalid).is_none());
        }
    }

    #[test]
    fn interleaved_images_events_and_closure_keep_their_route() {
        let a = ViewId::new(1).unwrap();
        let b = ViewId::new(55).unwrap();
        let mut out = vec![];
        let pixels = vec![87; 160 * 120 * 4];
        let image = Packet::Pixels(Frame {
            size: Size::new(160, 120),
            pixels: pixels.clone(),
        });
        for (id, packet) in [
            (a, Some(image)),
            (b, Some(Packet::Event(WebEvent::Edited))),
            (a, None),
            (b, None),
        ] {
            ProfileReply { id, packet }.write(&mut out).unwrap();
        }
        let mut input = Cursor::new(out);
        let first = ProfileReply::read(&mut input).unwrap().unwrap();
        assert_eq!(first.id, a);
        assert!(matches!(first.packet,Some(Packet::Pixels(f)) if f.pixels==pixels));
        let next = ProfileReply::read(&mut input).unwrap().unwrap();
        assert_eq!(next.id, b);
        assert!(matches!(next.packet, Some(Packet::Event(WebEvent::Edited))));
        for id in [a, b] {
            let close = ProfileReply::read(&mut input).unwrap().unwrap();
            assert!(close.packet.is_none() && close.id == id);
        }
        assert!(ProfileReply::read(&mut input).is_err());
        let mut heartbeat = vec![];
        ProfileReply::heartbeat(&mut heartbeat).unwrap();
        assert!(
            ProfileReply::read(&mut heartbeat.as_slice())
                .unwrap()
                .is_none()
        );
        assert!(ProfileReply::read(&mut heartbeat[..7].as_ref()).is_err());
    }
}
