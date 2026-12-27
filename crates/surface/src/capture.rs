//! One browser-initiated permission attempt on one view. No remembered grants,
//! origin wildcards, screen capture or device identifiers cross this boundary.
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

pub type CaptureId = NonZeroU32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Devices {
    Camera,
    Microphone,
    Both,
}

/// Only admit canonical network origins. Keep a tight display bound so
/// the complete ASCII origin fits in the browser's permission UI.
pub fn capture_origin(url: &str) -> Option<String> {
    let parsed = mellow_address::parse_web(url)?;
    if parsed.scheme() != "https"
        && !matches!(parsed.host()?,
        url::Host::Ipv4(ip) if ip.is_loopback())
        && !matches!(parsed.host()?, url::Host::Ipv6(ip) if ip.is_loopback())
        && parsed.host_str() != Some("localhost")
    {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    (origin.len() <= 120).then_some(origin)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureRequest {
    pub id: CaptureId,
    pub origin: String,
    pub devices: Devices,
}

impl CaptureRequest {
    pub fn valid(&self) -> bool {
        capture_origin(&self.origin).as_ref() == Some(&self.origin)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CaptureCommand {
    Listen { id: CaptureId, origin: String },
    Allow(CaptureRequest),
    Cancel(CaptureId),
}

impl CaptureCommand {
    pub fn valid(&self) -> bool {
        match self {
            Self::Listen { origin, .. } => capture_origin(origin).as_ref() == Some(origin),
            Self::Allow(request) => request.valid(),
            Self::Cancel(_) => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CaptureEvent {
    Listening(CaptureId),
    Asked(CaptureRequest),
    Granted(CaptureRequest),
    InUse { id: CaptureId, devices: Devices },
    Ended(CaptureId),
}

impl CaptureEvent {
    pub fn valid(&self) -> bool {
        match self {
            Self::Asked(r) | Self::Granted(r) => r.valid(),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, Packet, WebEvent};
    #[test]
    fn exact_origin_includes_the_scheme_and_port() {
        for (page, origin) in [
            ("https://EXAMPLE.com:443/x", "https://example.com"),
            ("https://dev.test:8000/room", "https://dev.test:8000"),
            ("http://[::1]:8080/hello", "http://[::1]:8080"),
            ("http://127.0.0.1:8000/", "http://127.0.0.1:8000"),
            ("http://localhost:3000", "http://localhost:3000"),
        ] {
            assert_eq!(capture_origin(page).as_deref(), Some(origin));
        }
        for page in [
            "http://localhost.dev",
            "http://10.0.0.9",
            "http://example.test",
            "https://localhost@evil.test",
            "chrome://settings",
            "data:text/plain,x",
            "about:blank",
        ] {
            assert!(capture_origin(page).is_none());
        }
        assert!(
            capture_origin(&format!(
                "https://{}.{}.net",
                "a".repeat(60),
                "b".repeat(60)
            ))
            .is_none()
        );
    }
    #[test]
    fn permissions_cannot_name_another_resource() {
        let request = CaptureRequest {
            id: CaptureId::MIN,
            origin: "https://site.test".into(),
            devices: Devices::Both,
        };
        let allow = Control::Capture(CaptureCommand::Allow(request.clone()));
        let mut bytes = Vec::new();
        allow.write(&mut bytes).unwrap();
        assert_eq!(Control::read(&mut bytes.as_slice()).unwrap(), allow);
        let asked = WebEvent::Capture(CaptureEvent::Asked(request.clone()));
        bytes.clear();
        Packet::Event(asked.clone()).write(&mut bytes).unwrap();
        assert!(matches!(Packet::read(&mut bytes.as_slice()),Ok(Packet::Event(e)) if e==asked));
        for origin in [
            "https://site.test/path",
            "https://site.test:443",
            "https://Site.test",
            "https://site.test?fake",
            "https://site.test#other",
            "https://site.test/",
            "https://user@site.test",
            "http://site.test",
        ] {
            let forged = CaptureRequest {
                origin: origin.into(),
                ..request.clone()
            };
            for command in [
                CaptureCommand::Allow(forged.clone()),
                CaptureCommand::Listen {
                    id: forged.id,
                    origin: forged.origin.clone(),
                },
            ] {
                bytes.clear();
                Control::Capture(command).write(&mut bytes).unwrap();
                assert!(Control::read(&mut bytes.as_slice()).is_err());
            }
            assert!(!WebEvent::Capture(CaptureEvent::Asked(forged)).valid());
        }
        for bad in [
            r#"{"Listen":{"id":0,"origin":"https://a.test"}}"#,
            r#"{"Allow":{"id":1,"origin":"https://a.test","devices":"Screen"}}"#,
            r#"{"Allow":{"id":1,"origin":"https://a.test","devices":"Both","remember":true}}"#,
        ] {
            assert!(serde_json::from_str::<CaptureCommand>(bad).is_err());
            assert!(serde_json::from_str::<crate::WebAction>(bad).is_err());
        }
    }
}
