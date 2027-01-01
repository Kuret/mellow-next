//! The project's own catalogue. Names and addresses are public facts; the
//! choice, order and wording are ours. See `catalog.json`.
use crate::Entry;
use std::sync::LazyLock;

/// Every interval lies in this range, whatever a list asks for.
pub(crate) const HOURS: std::ops::RangeInclusive<u32> = 8..=14 * 24;

static CATALOG: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../catalog.json")).expect("catalog.json is tested")
});

/// Built-in list metadata in display order, grouped by `Entry::group`.
pub fn catalog() -> &'static [Entry] {
    &CATALOG
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Group;
    use std::collections::BTreeSet;
    use url::Url;

    #[test]
    fn the_catalogue_is_valid() {
        let mut ids = BTreeSet::new();
        let mut urls = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut groups = Vec::new();
        for entry in catalog() {
            let id = &entry.id;
            assert!(ids.insert(id), "{id} is listed twice");
            assert!(urls.insert(&entry.url), "{id} repeats an address");
            assert!(names.insert(&entry.name), "{id} repeats a name");
            // The id names a file and is synced between devices.
            assert!(
                (1..=40).contains(&id.len())
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
                "{id}"
            );
            for address in [&entry.url, &entry.home] {
                let url = Url::parse(address).unwrap();
                assert_eq!(url.scheme(), "https", "{address}");
                assert_eq!(url.as_str(), address, "not in its normal form");
                assert!(url.domain().is_some_and(|host| host.contains('.')));
                assert!(url.username().is_empty() && url.password().is_none());
                assert!(url.port().is_none() && url.fragment().is_none());
            }
            assert!(HOURS.contains(&entry.hours), "{id}");
            assert!(
                !entry.licence.is_empty() && entry.licence.len() < 60,
                "{id}"
            );
            assert!(!entry.seed || entry.on, "{id} ships but is off");
            assert!(!entry.name.chars().any(mellow_address::unsafe_text));
            assert_eq!(
                entry.trusted,
                entry
                    .url
                    .starts_with("https://ublockorigin.github.io/uAssets/filters/"),
                "only uBlock Origin's own filters are trusted: {id}"
            );
            if groups.last() != Some(&entry.group) {
                groups.push(entry.group);
            }
        }
        assert!(groups.is_sorted(), "the groups are mixed: {groups:?}");
        assert_eq!(groups.len(), 8);
    }

    #[test]
    fn the_defaults_are_the_agreed_ones() {
        let ids = |pick: fn(&Entry) -> bool| -> BTreeSet<&str> {
            catalog()
                .iter()
                .filter(|entry| pick(entry))
                .map(|entry| entry.id.as_str())
                .collect()
        };
        assert_eq!(
            ids(|e| e.on),
            BTreeSet::from([
                "ubo-ads",
                "ubo-badware",
                "ubo-privacy",
                "ubo-unbreak",
                "ubo-quick",
                "easylist",
                "easyprivacy",
                "urlhaus",
                "peter-lowe",
                "adguard-dutch",
            ])
        );
        // The licences of the other two do not allow or confirm shipping.
        assert_eq!(
            ids(|e| e.on && !e.seed),
            BTreeSet::from(["urlhaus", "peter-lowe"])
        );
        assert_eq!(
            ids(|e| e.stop),
            BTreeSet::from(["ubo-badware", "urlhaus", "phishing"])
        );
        assert!(catalog().iter().all(|e| e.group != Group::Cookies || !e.on));
    }
}
