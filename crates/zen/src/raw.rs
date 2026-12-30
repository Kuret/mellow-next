//! Deserialize only the sidebar fields that affect the import. Keep records
//! borrowed until their turn so a large history is never built in memory.
use serde::{
    Deserialize, Deserializer,
    de::{self, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::fmt;

pub struct List<'a, const LIMIT: usize>(pub Vec<&'a RawValue>);

impl<'de: 'a, 'a, const LIMIT: usize> Deserialize<'de> for List<'a, LIMIT> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Array<const N: usize>;
        impl<'de, const N: usize> Visitor<'de> for Array<N> {
            type Value = List<'de, N>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write!(f, "at most {N} items")
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
                let mut out = vec![];
                while let Some(value) = seq.next_element::<&RawValue>()? {
                    if out.len() == N {
                        return Err(de::Error::invalid_length(N + 1, &self));
                    }
                    out.push(value);
                }
                Ok(List(out))
            }
        }
        d.deserialize_seq(Array::<LIMIT>)
    }
}

/// Container 0 is the ordinary context. Never coerce an unknown ID or
/// a malformed privacy marker into this context.
#[derive(Clone, Copy)]
pub struct Container(pub u32);

impl<'de> Deserialize<'de> for Container {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Identifier;
        impl Visitor<'_> for Identifier {
            type Value = Container;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a container number")
            }
            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Container, E> {
                if value {
                    return Err(E::invalid_type(de::Unexpected::Bool(true), &self));
                }
                Ok(Container(0))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Container, E> {
                u32::try_from(value).map(Container).map_err(E::custom)
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Container, E> {
                if matches!(value, "" | "false" | "0") {
                    return Ok(Container(0));
                }
                if value.starts_with('0') || !value.as_bytes().iter().all(u8::is_ascii_digit) {
                    return Err(E::invalid_type(de::Unexpected::Other("container"), &self));
                }
                value.parse().map(Container).map_err(E::custom)
            }
        }
        d.deserialize_any(Identifier)
    }
}

pub fn context(value: Option<Container>) -> u32 {
    value.map_or(0, |id| id.0)
}

pub struct Flag(bool);

// Deserialize scalars directly. The untagged enum visitor would buffer an
// entire untrusted JSON object before rejecting an invalid flag.
impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Scalar;
        impl Visitor<'_> for Scalar {
            type Value = Flag;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a flag")
            }
            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Flag, E> {
                Ok(Flag(value))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Flag, E> {
                Ok(Flag(value != 0))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Flag, E> {
                Ok(Flag(!matches!(value, "" | "0" | "false")))
            }
        }
        d.deserialize_any(Scalar)
    }
}

pub fn set(value: &Option<Flag>) -> bool {
    value.as_ref().is_some_and(|flag| flag.0)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sidebar<'a> {
    pub last_collected: Option<u64>,
    pub is_private: Option<Flag>,
    #[serde(borrow)]
    pub spaces: List<'a, 512>,
    #[serde(borrow)]
    pub tabs: List<'a, 10000>,
    #[serde(borrow)]
    pub folders: Option<List<'a, 5000>>,
    #[serde(borrow)]
    pub split_view_data: Option<List<'a, 2048>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    pub uuid: String,
    pub name: Option<String>,
    #[serde(alias = "isLocked")]
    pub locked: Option<Flag>,
    pub is_private: Option<Flag>,
    pub container_tab_id: Option<Container>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub prev_sibling_info: Option<Previous>,
    pub id: String,
    pub name: Option<String>,
    pub workspace_id: Option<String>,
    pub parent_id: Option<String>,
    pub split_view_group: Option<Flag>,
    pub is_live_folder: Option<Flag>,
    pub is_private: Option<Flag>,
    pub locked: Option<Flag>,
    pub user_context_id: Option<Container>,
}

#[derive(Deserialize)]
pub struct Previous {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab<'a> {
    pub zen_sync_id: Option<String>,
    #[serde(rename = "_zenIsActiveTab")]
    pub active: Option<Flag>,
    #[serde(skip)]
    pub from_session: bool,
    pub zen_workspace: Option<String>,
    pub group_id: Option<String>,
    pub user_context_id: Option<Container>,
    pub is_private: Option<Flag>,
    pub zen_essential: Option<Flag>,
    pub zen_is_empty: Option<Flag>,
    pub zen_is_glance: Option<Flag>,
    pub zen_live_folder_item_id: Option<Flag>,
    pub zen_static_label: Option<String>,
    pub pinned: Option<Flag>,
    pub index: Option<usize>,
    #[serde(borrow)]
    pub entries: Option<&'a RawValue>,
    #[serde(borrow, rename = "_zenPinnedInitialState")]
    pub pin: Option<Pin<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pin<'a> {
    #[serde(borrow)]
    pub entry: Option<&'a RawValue>,
    pub user_context_id: Option<Container>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry<'a> {
    pub url: String,
    pub title: Option<String>,
    #[serde(
        borrow,
        rename = "postdata_b64",
        alias = "postData_b64",
        alias = "postdata",
        alias = "postData"
    )]
    pub post: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Split<'a> {
    pub group_id: String,
    pub grid_type: Option<String>,
    #[serde(borrow)]
    pub tabs: List<'a, 64>,
    #[serde(borrow)]
    pub layout_tree: Option<&'a RawValue>,
}

pub fn parse<'a, T: Deserialize<'a>>(raw: &'a RawValue) -> Option<T> {
    serde_json::from_str(raw.get()).ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFile<'a> {
    #[serde(borrow)]
    pub windows: List<'a, 128>,
    pub is_private: Option<Flag>,
    pub session: Option<SessionInfo>,
    // A snapshot can itself contain a windows field. Never accept two
    // sidebar snapshots as a pair.
    #[serde(borrow)]
    pub spaces: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub last_update: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window<'a> {
    pub is_private: Option<Flag>,
    pub is_popup: Option<Flag>,
    pub is_taskbar_tab: Option<Flag>,
    pub is_mini_window: Option<Flag>,
    pub is_zen_unsynced: Option<Flag>,
    #[serde(borrow)]
    pub spaces: List<'a, 512>,
    #[serde(borrow)]
    pub tabs: List<'a, 10000>,
    #[serde(borrow)]
    pub split_view_data: Option<List<'a, 2048>>,
}

#[derive(Deserialize)]
pub struct TabKey {
    #[serde(rename = "zenSyncId")]
    pub id: String,
}
