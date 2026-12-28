//! Local raster icons are bound to an existing tab and its current navigation.
//! Never fetch a URL on restore. Do not retain the origin, path, title, source
//! file, or any decoder input in this cache.
use crate::{Session, Visit};
use mellow_model::Id;
use serde::{Deserialize, Serialize};

// The history and undo list occupy 2 and 3. Clearing all three kinds of data
// is one local transaction. Buckets keep a single write well below the limit
// on encrypted records and bound the cost of a page with a changing icon.
const FIRST: u32 = 4;
const BUCKETS: u32 = 32;
const LIMIT: usize = 6;
pub(super) const LAST_SLOT: u32 = FIRST + BUCKETS - 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SiteIcon {
    pub tab: String,
    pub navigation_id: String,
    pub width: u32,
    pub height: u32,
    #[serde(with = "pixels")]
    pub bgra: Vec<u8>,
}

mod pixels {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let data = String::deserialize(d)?;
        if data.len() > (64 * 64 * 4usize).div_ceil(3) * 4 {
            return Err(D::Error::custom("Invalid icon length."));
        }
        STANDARD.decode(data).map_err(D::Error::custom)
    }
}

impl SiteIcon {
    fn valid(&self) -> bool {
        (1..=64).contains(&self.width)
            && (1..=64).contains(&self.height)
            && self.bgra.len() == (self.width * self.height * 4) as usize
    }
}

fn slot(id: Id) -> u32 {
    FIRST + (id.as_u128() % BUCKETS as u128) as u32
}

fn remember(bucket: &mut Vec<SiteIcon>, icon: SiteIcon) {
    bucket.retain(|entry| entry.tab != icon.tab);
    bucket.insert(0, icon);
    bucket.truncate(LIMIT);
}

impl Session {
    pub(crate) fn store_icon(&self, visit: &Visit, width: u32, height: u32, bgra: Vec<u8>) -> bool {
        let Ok(id) = visit.id.parse() else {
            return false;
        };
        let icon = SiteIcon {
            tab: visit.id.clone(),
            navigation_id: visit.navigation_id.clone(),
            width,
            height,
            bgra,
        };
        if !icon.valid()
            || !self.preferences().remember_history
            || !self.current_visit(visit.id.clone()).is_some_and(|latest| {
                latest.navigation_id == visit.navigation_id && latest.url == visit.url
            })
        {
            return false;
        }
        self.client
            .update_local(slot(id), |bucket| remember(bucket, icon))
            .is_ok()
    }
}

#[uniffi::export]
impl Session {
    pub fn saved_icons(&self) -> Vec<SiteIcon> {
        let snap = self.visible_snapshot();
        let Some(model) = snap.model.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for key in FIRST..=LAST_SLOT {
            if let Ok(icons) = self.client.read_local::<Vec<SiteIcon>>(key) {
                for icon in icons.into_iter().take(LIMIT) {
                    if icon.valid()
                        && let Ok(id) = icon.tab.parse()
                        && slot(id) == key
                        && let Some(tab) = model.tab(id)
                        && tab.url.revision.to_string() == icon.navigation_id
                    {
                        out.push(icon);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    #[test]
    fn only_a_current_committed_get_can_save_a_raster() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let v = core
            .open_url(String::new(), "https://birds.test/".into())
            .unwrap();
        let mut page = Document::new(v.clone(), "Birds".into());
        let rgba = vec![1, 2, 3, 255];
        assert!(!page.remember_icon(&core, &v.url, 1, 1, rgba.clone()));
        page.committed(&core, v.url.clone(), true);
        assert!(!page.remember_icon(&core, "https://other.test/", 1, 1, rgba.clone()));
        assert!(!page.remember_icon(&core, &v.url, 1, 1, vec![0; 5]));
        assert!(!page.remember_icon(&core, &v.url, u32::MAX, 4, rgba.clone()));
        let rev = core.revision();
        assert!(page.remember_icon(&core, &v.url, 1, 1, rgba.clone()));
        assert_eq!(core.revision(), rev);
        assert!(!page.remember_icon(&core, &v.url, 1, 1, rgba.clone()));
        page.committed(&core, v.url.clone(), false);
        assert!(!page.remember_icon(&core, &v.url, 1, 1, rgba.clone()));
        assert_eq!(core.saved_icons()[0].bgra, rgba);
        drop(core);
        let core = Session::desktop(dir.path(), None).unwrap();
        assert_eq!(core.saved_icons().len(), 1);
        core.lock().unwrap();
        assert!(core.saved_icons().is_empty());
        core.unlock().unwrap();
        assert_eq!(core.saved_icons()[0].tab, v.id);
        core.navigate(
            v.id.clone(),
            v.navigation_id.clone(),
            "https://other.test/".into(),
        )
        .unwrap();
        assert!(core.saved_icons().is_empty());
        assert!(!core.store_icon(&v, 1, 1, rgba));
    }

    #[test]
    fn clear_and_history_opt_out_cover_icons_but_not_settings() {
        let dir = tempfile::tempdir().unwrap();
        let core = Session::desktop(dir.path(), None).unwrap();
        let a = core
            .open_url(String::new(), "https://birds.test/".into())
            .unwrap();
        let b = core
            .open_url(String::new(), "https://seals.test/".into())
            .unwrap();
        for v in [&a, &b] {
            assert!(core.store_icon(v, 2, 2, vec![20; 16]));
        }
        core.close_tab(b.id).unwrap();
        assert_eq!(core.saved_icons().len(), 1);
        let mut prefs = core.preferences();
        prefs.remember_history = false;
        core.save_preferences(prefs).unwrap();
        core.clear_history().unwrap();
        assert!(!core.preferences().remember_history);
        assert!(!core.store_icon(&a, 2, 2, vec![0; 16]));
        assert!(core.saved_icons().is_empty());
        assert!(core.reopen(String::new()).is_err());
    }

    #[test]
    fn bucket_limit_evicts_the_oldest_entries_first() {
        let mut data = vec![];
        for i in 0..10 {
            let item = SiteIcon {
                tab: i.to_string(),
                navigation_id: String::new(),
                width: 64,
                height: 64,
                bgra: vec![0; 16384],
            };
            remember(&mut data, item.clone());
            remember(&mut data, item);
        }
        assert_eq!(data.len(), LIMIT);
        assert_eq!(data[0].tab, "9");
        assert_eq!(data.last().unwrap().tab, "4");
        let text = serde_json::to_string(&data).unwrap();
        assert!(text.len() < 140000);
        assert_eq!(serde_json::from_str::<Vec<SiteIcon>>(&text).unwrap(), data);
    }
}
