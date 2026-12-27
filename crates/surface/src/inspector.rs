//! The browser engine owns its native developer tools window. This protocol
//! carries only local visibility requests and optional page coordinates.
//! No URLs, debugger methods, evaluation APIs or remote connections.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum InspectorCommand {
    Open { at: Option<(u32, u32)> },
    Close,
}

impl InspectorCommand {
    pub fn valid(self) -> bool {
        match self {
            Self::Open { at } => at.is_none_or(|(x, y)| x < 4096 && y < 2560),
            Self::Close => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum InspectorEvent {
    Ready,
    Focused(bool),
    Closed,
    Unavailable,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, Packet, WebEvent};

    #[test]
    fn only_a_local_window_request_can_cross_the_pipe() {
        let open = Control::Inspector(
            9,
            InspectorCommand::Open {
                at: Some((35, 122)),
            },
        );
        let mut bytes = Vec::new();
        open.write(&mut bytes).unwrap();
        assert_eq!(Control::read(&mut bytes.as_slice()).unwrap(), open);
        for bad in [
            Control::Inspector(0, InspectorCommand::Close),
            Control::Inspector(
                9,
                InspectorCommand::Open {
                    at: Some((u32::MAX, 0)),
                },
            ),
            Control::Inspector(
                9,
                InspectorCommand::Open {
                    at: Some((1, 2560)),
                },
            ),
        ] {
            bytes.clear();
            bad.write(&mut bytes).unwrap();
            assert!(Control::read(&mut bytes.as_slice()).is_err());
        }
        let extra = br#"{"Open":{"at":null,"url":"https://example.test/"}}"#;
        assert!(serde_json::from_slice::<InspectorCommand>(extra).is_err());
        assert!(!WebEvent::Inspector(0, InspectorEvent::Ready).valid());
    }

    #[test]
    fn close_notifications_identify_their_window() {
        let mut bytes = Vec::new();
        let event = WebEvent::Inspector(23, InspectorEvent::Closed);
        Packet::Event(event.clone()).write(&mut bytes).unwrap();
        assert!(matches!(Packet::read(&mut bytes.as_slice()),Ok(Packet::Event(e)) if e==event));
    }
}
