//! Input for the browser's own developer tools, on a separate local surface.
//! This protocol carries no debugger commands, evaluation APIs or arbitrary
//! URLs. A generation prevents late paints from a retired toolbox reappearing.
use super::{Input, MAX_TEXT, Pointer, Size, WebAction};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InspectorCommand {
    Open { size: Size, at: Option<(u32, u32)> },
    Input(Input),
    Action(WebAction),
    Close,
}

impl InspectorCommand {
    pub fn valid(&self) -> bool {
        match self {
            Self::Open { size, at } => size.valid() && at.is_none_or(|(x, y)| x < 4096 && y < 2560),
            Self::Input(Input::Resize(size)) => size.valid(),
            Self::Input(Input::Motion(x, y) | Input::Scroll(x, y)) => {
                x.abs() <= 65536. && y.abs() <= 65536.
            }
            Self::Action(
                a @ (WebAction::Key { .. }
                | WebAction::Click { .. }
                | WebAction::Text(_)
                | WebAction::Focus(_)
                | WebAction::Leave
                | WebAction::Edit(_)),
            ) => a.valid(),
            Self::Close => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InspectorEvent {
    Ready,
    Closed,
    Unavailable,
    Cursor(Pointer),
    Selection(String),
}

impl InspectorEvent {
    pub fn valid(&self) -> bool {
        !matches!(self, Self::Selection(text) if text.len() > MAX_TEXT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, Frame, Packet, WebEvent};

    #[test]
    fn tools_can_only_receive_local_view_input() {
        let open = Control::Inspector(
            9,
            InspectorCommand::Open {
                size: Size::new(720, 344).scaled(1.25),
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
                    size: Size::new(510, 410),
                    at: Some((u32::MAX, 0)),
                },
            ),
            Control::Inspector(9, InspectorCommand::Input(Input::Key(11, true))),
            Control::Inspector(
                9,
                InspectorCommand::Action(WebAction::Load("https://example.test/".into())),
            ),
            Control::Inspector(
                9,
                InspectorCommand::Action(WebAction::Text("x".repeat(MAX_TEXT + 1))),
            ),
            Control::Inspector(
                9,
                InspectorCommand::Input(Input::Resize(Size {
                    width: u32::MAX,
                    height: 50,
                    scale: 0,
                })),
            ),
        ] {
            bytes.clear();
            bad.write(&mut bytes).unwrap();
            assert!(Control::read(&mut bytes.as_slice()).is_err());
        }
        assert!(!WebEvent::Inspector(0, InspectorEvent::Ready).valid());
    }

    #[test]
    fn inspector_paints_never_become_page_frames() {
        let view = Size::new(440, 180);
        let mut bytes = Vec::new();
        let pixels = vec![17; 440 * 180 * 4];
        Packet::Inspector(
            23,
            Frame {
                size: view,
                pixels: pixels.clone(),
            },
        )
        .write(&mut bytes)
        .unwrap();
        let event = WebEvent::Inspector(23, InspectorEvent::Closed);
        Packet::Event(event.clone()).write(&mut bytes).unwrap();
        let mut input = bytes.as_slice();
        let Packet::Inspector(23, frame) = Packet::read(&mut input).unwrap() else {
            panic!()
        };
        assert_eq!(frame.size, view);
        assert_eq!(frame.pixels, pixels);
        assert!(matches!(Packet::read(&mut input),Ok(Packet::Event(e)) if e==event));
        assert!(input.is_empty());
        assert!(Packet::read(&mut &bytes[..26]).is_err());
    }
}
