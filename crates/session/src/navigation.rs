use crate::{LabError, Session};
use mellow_address::{Destination, page, resolve, unsafe_text};
use mellow_model::{Command, HOME, Id, Item, Parent, Placement};
use std::str::FromStr;

#[derive(Clone, Debug, uniffi::Record)]
pub struct Address {
    pub url: String,
    pub host: String,
    pub search: bool,
}

impl From<Destination> for Address {
    fn from(a: Destination) -> Self {
        Self {
            url: a.url,
            host: a.host,
            search: a.search,
        }
    }
}

/// Use the same ASCII scheme, host and optional port in every site panel
/// and upload review. Paths, credentials, query strings and page titles
/// cannot label a permission request.
#[uniffi::export]
pub fn site_origin(page: String) -> Option<String> {
    mellow_address::dialog_origin(&page)
}

/// Only these display fields cross from an offered attachment into the
/// platform file picker. Never retain a signed URL as download metadata.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DownloadDetails {
    pub origin: String,
    pub name: String,
    pub max_bytes: u64,
}

#[uniffi::export]
pub fn download_details(url: String, suggestion: String) -> Option<DownloadDetails> {
    let source = mellow_address::parse_web(&url)?;
    Some(DownloadDetails {
        origin: source.origin().ascii_serialization(),
        name: mellow_address::download_name(&suggestion),
        max_bytes: mellow_address::DOWNLOAD_LIMIT,
    })
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Visit {
    pub id: String,
    pub navigation_id: String,
    pub url: String,
}

#[uniffi::export]
pub fn search_engines() -> Vec<String> {
    mellow_address::SEARCH_ENGINES
        .into_iter()
        .map(String::from)
        .collect()
}

/// Applied locally to subresources. The embedded host list has no network access.
#[uniffi::export]
pub fn blocked_request(url: String) -> bool {
    mellow_address::blocked(&url)
}

/// System WebView does not expose a Chromium resource type. Use its
/// fetch metadata when available and otherwise pass "other".
#[uniffi::export]
pub fn blocked_resource(url: String, document: String, kind: String, method: String) -> bool {
    mellow_blocking::blocked(&url, &document, &kind, &method)
}

#[uniffi::export]
pub fn cosmetic_script(url: String) -> Option<String> {
    mellow_blocking::cosmetic_script(&url)
}

#[uniffi::export]
pub fn filter_domains() -> Vec<String> {
    mellow_address::filter_domains()
        .into_iter()
        .map(String::from)
        .collect()
}

#[uniffi::export]
pub fn address(input: String, provider: String) -> Option<Address> {
    resolve(&input, &provider).map(Into::into)
}

#[uniffi::export]
pub fn web_address(url: String) -> Option<Address> {
    page(&url).map(Into::into)
}

/// A history entry may only inherit information from its own document.
#[uniffi::export]
pub fn same_web_origin(first: String, second: String) -> bool {
    matches!((mellow_address::parse_web(&first), mellow_address::parse_web(&second)),
        (Some(a), Some(b)) if a.origin() == b.origin())
}

pub(crate) fn space_id(space: &str) -> Result<Id, LabError> {
    if space.is_empty() {
        return Ok(HOME);
    }
    Id::from_str(space).map_err(|_| LabError::Space)
}

fn clean_title(raw: &str) -> String {
    // Drop direction overrides and control characters without cutting a UTF-8 code point.
    let mut result = String::new();
    for c in raw.trim().chars().filter(|c| !unsafe_text(*c)) {
        if result.len() + c.len_utf8() > 768 {
            break;
        }
        result.push(c);
    }
    result.trim().to_owned()
}

#[uniffi::export]
impl Session {
    /// A live engine may be parked in a different Space. Check the original
    /// tab identity before a renderer event or a resume, even when it is hidden.
    pub fn current_visit(&self, tab: String) -> Option<Visit> {
        let id: Id = tab.parse().ok()?;
        let snap = self.client.snapshot();
        let data = snap.model.as_ref()?.tab(id)?;
        Some(Visit {
            id: tab,
            navigation_id: data.url.revision.to_string(),
            url: data.url.value.clone(),
        })
    }

    /// The shell opens an engine only in response to a local gesture. Blank targets
    /// create a new tab. An existing tab always supplies the revision it displayed.
    pub fn open_url(&self, space: String, url: String) -> Result<Visit, LabError> {
        self.open_in_folder(space, String::new(), url)
    }

    /// Keep a link by opening just its URL in the chosen destination. No
    /// temporary tab in another Space, preview identifier or engine state.
    pub fn open_in_folder(
        &self,
        space: String,
        folder: String,
        url: String,
    ) -> Result<Visit, LabError> {
        // A delayed Keep callback can run before the first watchdog tick
        // after resume. Recheck access without extending the idle deadline.
        if self.is_protected() && !self.protected_active() {
            return Err(LabError::Locked);
        }
        let space = space_id(&space)?;
        let snap = self.client.snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        if !model.spaces.contains_key(&space) {
            return Err(LabError::Space);
        }
        let mut at = Placement::end(space);
        if !folder.is_empty() {
            let id: Id = folder.parse().map_err(|_| LabError::Destination)?;
            if model.space_of(id) != Some(space)
                || !matches!(
                    model.nodes.get(&id).map(|node| &node.item),
                    Some(Item::Folder(_))
                )
            {
                return Err(LabError::Destination);
            }
            at.parent = Parent::Folder(id);
        }
        let dest = page(&url).ok_or(LabError::Address)?;
        let id = Id::new_v4();
        let operation = self
            .client
            .edit(Command::Open {
                id,
                at,
                title: dest.host,
                url: dest.url.clone(),
            })
            .map_err(|_| LabError::Save)?;
        Ok(Visit {
            id: id.to_string(),
            navigation_id: operation.to_string(),
            url: dest.url,
        })
    }

    /// The app also uses this after a main-frame navigation within the live page.
    /// No-op redirects and stale callbacks must not race a newer navigation.
    pub fn navigate(&self, tab: String, expected: String, url: String) -> Result<Visit, LabError> {
        let id: Id = tab.parse().map_err(|_| LabError::Tab)?;
        let prior: Id = expected.parse().map_err(|_| LabError::Changed)?;
        let url = page(&url).ok_or(LabError::Address)?.url;
        let snap = self.client.snapshot();
        let current = snap
            .model
            .as_ref()
            .ok_or(LabError::Locked)?
            .tab(id)
            .ok_or(LabError::Changed)?;
        if current.url.revision != prior {
            return Err(LabError::Changed);
        }
        let next = if current.url.value == url {
            prior
        } else {
            self.client
                .edit(Command::Navigate {
                    id,
                    prior,
                    url: url.clone(),
                })
                .map_err(|_| LabError::Save)?
        };
        Ok(Visit {
            id: tab,
            navigation_id: next.to_string(),
            url,
        })
    }

    pub fn describe(&self, tab: String, expected: String, title: String) -> Result<bool, LabError> {
        let id = tab.parse().map_err(|_| LabError::Tab)?;
        let navigation = expected.parse().map_err(|_| LabError::Changed)?;
        let snap = self.client.snapshot();
        let model = snap.model.as_ref().ok_or(LabError::Locked)?;
        let Some(current) = model.tab(id) else {
            return Ok(false);
        };
        let title = clean_title(&title);
        if current.url.revision != navigation
            || current.renamed
            || title.is_empty()
            || model.label(id) == Some(&title)
        {
            return Ok(false);
        }
        self.client
            .edit(Command::DocumentTitle {
                id,
                navigation,
                title,
            })
            .map_err(|_| LabError::Save)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;

    #[test]
    fn keeping_a_url_never_transits_another_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        let space = s.create_space("Reading".into()).unwrap();
        let folder = s
            .perform(Action::NewFolder, space.clone(), "Later".into())
            .unwrap();
        let url = "https://example.test/note".to_owned();
        assert!(
            s.open_in_folder("".into(), folder.clone(), url.clone())
                .is_err()
        );
        assert!(
            s.open_in_folder(space.clone(), folder.clone(), "file:///etc/hosts".into())
                .is_err()
        );
        let tab = s
            .open_in_folder(space.clone(), folder.clone(), url.clone())
            .unwrap();
        assert!(
            s.open_in_folder(space.clone(), tab.id.clone(), url)
                .is_err()
        );
        let rows = s.workspace(space).rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].parent_id, folder);
        assert_eq!(rows[1].id, tab.id);
        assert_eq!(rows[1].url, tab.url);
        assert_eq!(rows[1].title, "example.test");
        assert!(s.sidebar().rows.is_empty());
        assert!(s.recent().is_empty());
    }

    #[test]
    fn only_a_live_main_frame_can_advance_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::desktop(dir.path(), None).unwrap();
        for bad in [
            "about:blank",
            "javascript:alert(1)",
            "ordinary search terms",
            "https://user:pass@site.test/",
        ] {
            assert!(s.open_url("".into(), bad.into()).is_err());
        }
        let start = s
            .open_url("".into(), "https://example.test".into())
            .unwrap();
        let id = &start.id;
        let first = &start.navigation_id;
        assert_eq!(s.sidebar().rows[0].host, "example.test");
        assert_eq!(s.current_visit(id.clone()).unwrap().navigation_id, *first);
        s.lock().unwrap();
        assert!(s.current_visit(id.clone()).is_none());
        s.unlock().unwrap();
        let before = s.revision();
        assert_eq!(
            &s.navigate(id.clone(), first.clone(), start.url)
                .unwrap()
                .navigation_id,
            first
        );
        assert_eq!(s.revision(), before);
        let second = s
            .navigate(id.clone(), first.clone(), "https://example.test/new".into())
            .unwrap()
            .navigation_id;
        assert!(
            s.navigate(id.clone(), first.clone(), "https://late.test".into())
                .is_err()
        );
        assert!(
            !s.describe(id.clone(), first.clone(), "Old title".into())
                .unwrap()
        );
        assert!(
            s.describe(id.clone(), second.clone(), "Today\u{202e}\n ".into())
                .unwrap()
        );
        assert_eq!(s.sidebar().rows[0].title, "Today");
        assert_eq!(s.current_visit(id.clone()).unwrap().navigation_id, second);
        assert!(
            !s.describe(id.clone(), second.clone(), "Today".into())
                .unwrap()
        );
        assert!(
            s.describe(id.clone(), second.clone(), "🌛".repeat(900))
                .unwrap()
        );
        assert!(s.sidebar().rows[0].title.len() <= 768);
        s.perform(Action::Rename, id.clone(), "Mine".into())
            .unwrap();
        assert!(
            !s.describe(id.clone(), second.clone(), "Override".into())
                .unwrap()
        );
        s.checkpoint().unwrap();
        s.lock().unwrap();
        let view = s.sidebar();
        assert!(
            view.rows.is_empty()
                && view.spaces.is_empty()
                && view.essentials.is_empty()
                && view.space_name.is_empty()
        );
        assert!(
            s.open_url("".into(), "https://example.test".into())
                .is_err()
        );
        s.unlock().unwrap();
        drop(s);
        let s = Session::desktop(dir.path(), None).unwrap();
        let row = s.sidebar().rows.remove(0);
        assert_eq!(row.navigation_id, second);
        assert_eq!(row.url, "https://example.test/new");
        assert!(row.renamed);
        assert_eq!(row.title, "Mine");
        s.perform(Action::Close, id.clone(), "".into()).unwrap();
        assert!(
            s.navigate(id.clone(), second.clone(), "https://example.test/".into())
                .is_err()
        );
        assert!(!s.describe(id.clone(), second, "Too late".into()).unwrap());
    }
}
