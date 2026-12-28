//! Local, read-only view of a renderer accessibility tree. A new subscription
//! invalidates every earlier reply, including results queued behind video.
use crate::unsafe_text;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PageRole {
    Text,
    Heading,
    Link,
    Button,
    CheckBox,
    Radio,
    Switch,
    TextField,
    Password,
    Search,
    Multiline,
    ComboBox,
    Option,
    List,
    ListItem,
    Image,
    Navigation,
    Main,
    Region,
    Dialog,
    Alert,
    Status,
    Progress,
    Slider,
    Tab,
    MenuItem,
    Table,
    Row,
    Cell,
    ColumnHeader,
    RowHeader,
    Article,
    Banner,
    Form,
    Footer,
    Complementary,
    Separator,
}

/// Only accessibility names cross the boundary. In particular there is no
/// facility for asking for a form value, DOM attribute or document markup.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageNode {
    pub id: u32,
    pub role: PageRole,
    pub label: String,
    pub flags: u16,
    pub level: u8,
}

impl PageNode {
    pub const FOCUSED: u16 = 1;
    pub const DISABLED: u16 = 2;
    pub const CHECKED: u16 = 4;
    pub const MIXED: u16 = 8;
    pub const SELECTED: u16 = 16;
    pub const EXPANDED: u16 = 32;
    pub const COLLAPSED: u16 = 64;
    pub const MAX_LABEL: usize = 1024;

    fn valid(&self) -> bool {
        self.id != 0
            && self.label.len() <= Self::MAX_LABEL
            && !self.label.chars().any(unsafe_text)
            && self.flags < 128
            && (self.flags & Self::CHECKED == 0 || self.flags & Self::MIXED == 0)
            && (self.flags & Self::EXPANDED == 0 || self.flags & Self::COLLAPSED == 0)
            && self.level <= 9
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageSemantics {
    pub generation: u32,
    pub nodes: Vec<PageNode>,
    pub truncated: bool,
}

impl PageSemantics {
    // Budget for worst-case JSON escaping, always below the event limit.
    pub const MAX_NODES: usize = 384;
    pub const MAX_LABEL_BYTES: usize = 28 * 1024;

    pub fn valid(&self) -> bool {
        if self.generation == 0 || self.nodes.len() > Self::MAX_NODES {
            return false;
        }
        let mut ids = HashSet::with_capacity(self.nodes.len());
        let mut bytes = 0;
        let mut focused = false;
        for node in &self.nodes {
            bytes += node.label.len();
            if !node.valid() || bytes > Self::MAX_LABEL_BYTES || !ids.insert(node.id) {
                return false;
            }
            if node.flags & PageNode::FOCUSED != 0 && std::mem::replace(&mut focused, true) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAX_PACKET, Packet, WebEvent};

    #[test]
    fn bounded_semantics_fit_on_the_normal_view_pipe() {
        let doc = PageSemantics {
            generation: u32::MAX,
            nodes: (0..PageSemantics::MAX_NODES)
                .map(|i| PageNode {
                    id: u32::MAX - i as u32,
                    role: PageRole::Complementary,
                    label: if i < PageSemantics::MAX_LABEL_BYTES / PageNode::MAX_LABEL {
                        "\\".repeat(PageNode::MAX_LABEL)
                    } else {
                        String::new()
                    },
                    flags: PageNode::DISABLED | PageNode::MIXED | PageNode::COLLAPSED,
                    level: 9,
                })
                .collect(),
            truncated: true,
        };
        let mut bytes = vec![];
        Packet::Event(WebEvent::Accessibility(doc.clone()))
            .write(&mut bytes)
            .unwrap();
        assert!(bytes.len() < MAX_PACKET);
        let Packet::Event(WebEvent::Accessibility(decoded)) =
            Packet::read(&mut bytes.as_slice()).unwrap()
        else {
            panic!()
        };
        assert_eq!(doc, decoded);
        let mut larger = doc;
        larger.nodes.last_mut().unwrap().label.push('x');
        assert!(!larger.valid());
    }

    #[test]
    fn reject_ambiguous_or_malformed_accessibility_nodes() {
        let node = PageNode {
            id: 1,
            role: PageRole::Link,
            label: "Nearby".into(),
            flags: PageNode::FOCUSED,
            level: 0,
        };
        let mut doc = PageSemantics {
            generation: 1,
            nodes: vec![node.clone(), node],
            truncated: false,
        };
        assert!(!doc.valid());
        doc.nodes[1].id = 2;
        assert!(!doc.valid());
        doc.nodes[1].flags = PageNode::COLLAPSED | PageNode::EXPANDED;
        assert!(!doc.valid());
        doc.nodes[1].flags = 0;
        assert!(doc.valid());
        doc.nodes[1].label.push('\u{202e}');
        assert!(!doc.valid());
        doc.nodes.pop();
        doc.generation = 0;
        assert!(!doc.valid());
    }
}
