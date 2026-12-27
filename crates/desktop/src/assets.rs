use gpui::{AssetSource, SharedString};
use std::borrow::Cow;
include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, name: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let key = name.trim_end_matches(".svg");
        Ok(ICONS
            .binary_search_by_key(&key, |pair| pair.0)
            .ok()
            .map(|index| Cow::Borrowed(ICONS[index].1)))
    }
    fn list(&self, dir: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(dir))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_bundled_icon_resolves_by_name() {
        for (name, _) in ICONS {
            assert!(Assets.load(name).unwrap().is_some(), "{name}");
        }
    }
}
