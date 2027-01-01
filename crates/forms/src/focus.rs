//! Where the focused sign-in field is in its view. A box only places a
//! button in the shell. It never selects a field or authorizes a fill.
use super::Document;
use serde::{Deserialize, Serialize};

/// The border box of the field, from the top left of the top document's
/// viewport, with the viewport's size in the same units. CSS pixels are
/// fine: the shell scales the box to the pane, so an adapter needs no zoom
/// or display scale.
///
/// An adapter sends a box only for the focused field of the latest form
/// report, under the same document and revision, and again whenever the
/// field or the viewport moves or resizes. The box can lie partly or wholly
/// outside the viewport. The shell clips it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldBox {
    pub document: Document,
    pub revision: u64,
    /// The focused field of that revision.
    pub field: u64,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub view_width: u32,
    pub view_height: u32,
}

impl FieldBox {
    pub const MAX_SIDE: u32 = 16384;
    pub const MAX_OFFSET: u32 = 1 << 20;

    pub fn valid(&self) -> bool {
        self.document.valid()
            && self.revision != 0
            && self.field != 0
            && (1..=Self::MAX_SIDE).contains(&self.width)
            && (1..=Self::MAX_SIDE).contains(&self.height)
            && (1..=Self::MAX_SIDE).contains(&self.view_width)
            && (1..=Self::MAX_SIDE).contains(&self.view_height)
            && self.x.unsigned_abs() <= Self::MAX_OFFSET
            && self.y.unsigned_abs() <= Self::MAX_OFFSET
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed() -> FieldBox {
        let origin = "https://site.test".to_owned();
        FieldBox {
            document: Document {
                generation: 1,
                top: 2,
                frame: 2,
                frame_id: 0,
                top_origin: origin.clone(),
                origin,
            },
            revision: 1,
            field: 3,
            x: -40,
            y: 12,
            width: 240,
            height: 32,
            view_width: 1280,
            view_height: 720,
        }
    }

    #[test]
    fn a_box_needs_a_document_a_field_and_a_bounded_area() {
        assert!(boxed().valid());
        let edits: [fn(&mut FieldBox); 10] = [
            |b| b.view_width = 0,
            |b| b.view_height = FieldBox::MAX_SIDE + 1,
            |b| b.revision = 0,
            |b| b.field = 0,
            |b| b.width = 0,
            |b| b.height = 0,
            |b| b.width = FieldBox::MAX_SIDE + 1,
            |b| b.x = i32::MIN,
            |b| b.y = i32::MAX,
            |b| b.document.origin = "http://site.test".into(),
        ];
        for edit in edits {
            let mut changed = boxed();
            edit(&mut changed);
            assert!(!changed.valid());
        }
    }

    #[test]
    fn an_unknown_member_is_refused() {
        let mut value = serde_json::to_value(boxed()).unwrap();
        assert_eq!(
            serde_json::from_value::<FieldBox>(value.clone()).unwrap(),
            boxed()
        );
        value["value"] = "fixture".into();
        assert!(serde_json::from_value::<FieldBox>(value).is_err());
    }
}
