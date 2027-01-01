//! The blocker inside the phone apps. A document keeps the policy it
//! started with: a new one is only put in place by `prepare`, and by the
//! check of a main document. Without a policy every request is refused.
use super::{
    FilterPreview, GeckoRules, Lists, MobileDocument, MobileVerdict, Overlay, RuleFile, lists,
    rule_text, switch,
};
use crate::{LabError, Session};
use mellow_blocking::{
    Base, Document, Flavor, Kind, Library, Policy, Query, Target, Trust, Verdict, page_scripts,
};
use mellow_filters::{InUse, Ready};
use mellow_model::Id;
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub(super) type Previewed = Result<FilterPreview, LabError>;

/// Policies per Space. Kept in the session, so locking it drops them.
#[derive(Default)]
pub(crate) struct PageRules {
    base: Option<(String, Arc<Base>)>,
    spaces: BTreeMap<Id, Active>,
}

struct Active {
    base: String,
    overlay: Overlay,
    policy: Arc<Policy>,
    /// Recent documents, for the later question about class names.
    documents: VecDeque<(String, Arc<Document>)>,
}

/// The blocker for the apps.
#[derive(uniffi::Object)]
pub struct MobileFilters {
    session: Arc<Session>,
    lists: Arc<Lists>,
    library: PathBuf,
    /// Keeps the newest files that an app received while it reads them. The
    /// store itself keeps the set before the current one.
    reading: Mutex<VecDeque<InUse>>,
    /// WebKit on iOS. Otherwise Android WebView, a mobile Chromium.
    ios: bool,
}

fn kind(name: &str) -> Kind {
    match name {
        "document" => Kind::Document,
        "frame" => Kind::Frame,
        "script" => Kind::Script,
        "style" => Kind::Style,
        "image" => Kind::Image,
        "font" => Kind::Font,
        "media" => Kind::Media,
        "fetch" => Kind::Fetch,
        "object" => Kind::Object,
        "ping" => Kind::Ping,
        "popup" => Kind::Popup,
        "websocket" => Kind::WebSocket,
        _ => Kind::Other,
    }
}

fn digest(hex: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    if hex.len() != 64 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

impl MobileFilters {
    fn target(&self, flavor: Flavor) -> Target {
        Target {
            flavor,
            mobile: true,
        }
    }

    /// The policy in place for this Space, if it may still be used.
    fn policy(&self, space: &str) -> Option<(Id, Arc<Policy>)> {
        // An expired grant locks here, which also clears the policies.
        self.session.require_unlocked().ok()?;
        let id = self.session.filter_space(space).ok()?;
        let rules = self.session.page_rules.lock().ok()?;
        Some((id, rules.spaces.get(&id)?.policy.clone()))
    }

    fn load(&self, target: Target) -> Result<(String, Arc<Base>), LabError> {
        // A damaged file gives way to the one before it, then the shipped one.
        for _ in 0..3 {
            let (ready, _reading) =
                (self.lists.manager.take(target)).map_err(|_| LabError::Filters)?;
            let current = self
                .session
                .page_rules
                .lock()
                .map_err(|_| LabError::Filters)?;
            if let Some((sha, base)) = current
                .base
                .as_ref()
                .filter(|(sha, _)| *sha == ready.sha256)
            {
                return Ok((sha.clone(), base.clone()));
            }
            drop(current);
            let opened = digest(&ready.sha256)
                .zip(std::fs::read(&ready.path).ok())
                .and_then(|(sha, bytes)| Base::open(bytes, sha).ok());
            match opened {
                Some(base) => return Ok((ready.sha256, base)),
                None => self.lists.manager.refuse(target, &ready.sha256),
            }
        }
        Err(LabError::Filters)
    }

    fn replace(&self, space: &str) -> Result<(), LabError> {
        let overlay = self.session.filter_overlay(space)?;
        let id = self.session.filter_space(space)?;
        self.choose()?;
        let (sha, base) = self.load(self.target(if self.ios {
            Flavor::WebKit
        } else {
            Flavor::Chromium
        }))?;
        {
            let rules = self
                .session
                .page_rules
                .lock()
                .map_err(|_| LabError::Filters)?;
            if rules
                .spaces
                .get(&id)
                .is_some_and(|now| now.base == sha && now.overlay == overlay)
            {
                return Ok(());
            }
        }
        let library = std::fs::read(&self.library).map_err(|_| LabError::Filters)?;
        let library = Library::open(&library).map_err(|_| LabError::Filters)?;
        let policy = Policy::new(base.clone(), library, &overlay).map_err(|_| LabError::Filters)?;
        if !policy.self_check() {
            return Err(LabError::Filters);
        }
        let mut rules = self
            .session
            .page_rules
            .lock()
            .map_err(|_| LabError::Filters)?;
        // Locked while this was being prepared. Keep nothing. Don't ask for
        // the grant here: an expired one locks, and that needs these rules.
        if self.session.client.snapshot().model.is_none() {
            return Err(LabError::Locked);
        }
        rules.base = Some((sha.clone(), base));
        rules.spaces.insert(
            id,
            Active {
                base: sha,
                overlay,
                policy,
                documents: VecDeque::new(),
            },
        );
        Ok(())
    }

    fn refuse(&self, flavor: Flavor, sha256: &str) {
        if digest(sha256).is_some() {
            self.lists.manager.refuse(self.target(flavor), sha256);
        }
    }

    fn keep(&self, guard: InUse) {
        let mut reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        reading.push_back(guard);
        if reading.len() > 4 {
            reading.pop_front();
        }
    }

    /// Another session of this app may have chosen other lists meanwhile.
    fn choose(&self) -> Result<(), LabError> {
        self.lists.select(self.session.filter_selection()?);
        Ok(())
    }

    /// Without this Space's own rules, which never enter the shared folder.
    fn shared_rules(&self) -> Result<String, LabError> {
        let (own, shared) = self.session.filter_models()?;
        Ok(rule_text(&shared.as_ref().unwrap_or(&own).filters))
    }
}

impl Session {
    /// Nothing here is kept. Each call converts the rules again.
    pub(super) fn private_webkit_rules(
        &self,
        space: &str,
    ) -> Result<Vec<PrivateRuleList>, LabError> {
        let (own, shared) = self.filter_models()?;
        switch(&own, self.filter_space(space)?)?;
        let rules = rule_text(&own.filters);
        if shared.is_none() || rules.is_empty() {
            return Ok(vec![]);
        }
        let target = Target {
            flavor: Flavor::WebKit,
            mobile: true,
        };
        let lists =
            mellow_blocking::webkit_lists(target, &[], &rules).map_err(|_| LabError::Filters)?;
        Ok(lists
            .into_iter()
            .map(|list| PrivateRuleList {
                id: list.id,
                json: list.json,
            })
            .collect())
    }
}

#[uniffi::export]
impl MobileFilters {
    /// Open the shared list store for the platform. This does not authorize requests.
    /// An isolated or protected Space opens its own from its own session. It
    /// uses the store that the ordinary session already opened.
    ///
    /// The store makes its own `blocking` folder inside `data`, so pass the
    /// folder above it. `shipped` holds `lists/` and `ublock/library.json`.
    #[uniffi::constructor]
    pub fn open(
        session: Arc<Session>,
        data: String,
        shipped: String,
        ios: bool,
    ) -> Result<Arc<Self>, LabError> {
        let shipped = Path::new(&shipped);
        let lists = match session.list_store() {
            Some(lists) => lists,
            None if session.is_isolated() => return Err(LabError::Filters),
            None => {
                let lists = Lists::open(Path::new(&data), &shipped.join("lists"))?;
                session.attach_lists(lists.clone())?;
                lists
            }
        };
        Ok(Arc::new(Self {
            session,
            lists,
            library: shipped.join("ublock").join("library.json"),
            reading: Mutex::default(),
            ios,
        }))
    }

    /// Call off the main thread. True means pages may load. Call it again
    /// after a change of the settings, before reloading the page.
    pub fn prepare(&self, space: String) -> bool {
        self.replace(&space).is_ok()
    }

    /// `kind` is a Kind name in lower case.
    pub fn check(
        &self,
        space: String,
        url: String,
        source: String,
        top: String,
        kind: String,
        method: String,
    ) -> MobileVerdict {
        let kind = self::kind(&kind);
        // A new document takes the newest rules. If those can't be built,
        // the last good ones stay, as long as this Space is open.
        if kind == Kind::Document {
            let _ = self.replace(&space);
        }
        let Some((_, policy)) = self.policy(&space) else {
            return match kind {
                Kind::Document => MobileVerdict::Stop,
                _ => MobileVerdict::Block,
            };
        };
        match policy.check(&Query {
            url: &url,
            source: &source,
            top: &top,
            kind,
            method: &method,
        }) {
            Verdict::Allow => MobileVerdict::Allow,
            Verdict::Block => MobileVerdict::Block,
            Verdict::Stop => MobileVerdict::Stop,
            Verdict::Rewrite(url) => MobileVerdict::Rewrite { url },
            Verdict::Replace { mime, body } => MobileVerdict::Replace { mime, body },
        }
    }

    /// Return scripts for the current document and top-level site.
    pub fn document(&self, space: String, url: String, top: String) -> MobileDocument {
        let Some((id, policy)) = self.policy(&space) else {
            return MobileDocument {
                main_script: String::new(),
                isolated_script: String::new(),
                generic: false,
            };
        };
        let document = Arc::new(policy.document(&url, &top));
        let scripts = page_scripts(&url, &document);
        let generic = document.generic;
        if let Ok(mut rules) = self.session.page_rules.lock()
            && let Some(active) = rules.spaces.get_mut(&id)
        {
            active.documents.retain(|(known, _)| *known != url);
            active.documents.push_back((url, document));
            if active.documents.len() > 32 {
                active.documents.pop_front();
            }
        }
        MobileDocument {
            main_script: scripts.main,
            isolated_script: scripts.isolated,
            generic,
        }
    }

    /// Resolve generic selectors for observed names in this document.
    pub fn selectors(
        &self,
        space: String,
        url: String,
        classes: Vec<String>,
        ids: Vec<String>,
    ) -> Vec<String> {
        let Some((id, policy)) = self.policy(&space) else {
            return vec![];
        };
        let document = self.session.page_rules.lock().ok().and_then(|rules| {
            let documents = &rules.spaces.get(&id)?.documents;
            Some(documents.iter().find(|(known, _)| *known == url)?.1.clone())
        });
        // Only a document that asked for its scripts can ask for more.
        let Some(document) = document else {
            return vec![];
        };
        let classes: Vec<_> = classes.iter().map(String::as_str).collect();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        policy.selectors(&document, &classes, &ids)
    }

    /// Resolve the top-level site switch for this Space.
    pub fn active(&self, space: String, top: String) -> bool {
        // The saved settings answer this, also while no rules can load.
        self.session
            .filter_site(space, top)
            .is_none_or(|page| page.on)
    }

    /// Return the current immutable base and a private in-memory overlay for GeckoView.
    pub fn gecko_rules(&self, space: String) -> Result<GeckoRules, LabError> {
        let overlay = self.session.filter_overlay(&space)?;
        self.choose()?;
        let target = self.target(Flavor::Gecko);
        let (ready, guard) = (self.lists.manager.take(target)).map_err(|_| LabError::Filters)?;
        self.keep(guard);
        let Ready {
            generation,
            sha256,
            path,
        } = ready;
        Ok(GeckoRules {
            generation,
            sha256,
            path: path.to_str().ok_or(LabError::Filters)?.into(),
            overlay: serde_json::to_string(&overlay).map_err(|_| LabError::Filters)?,
        })
    }

    /// The file from `gecko_rules` did not match its checksum. The next call
    /// returns the one before it, and in the end the shipped one.
    pub fn refuse_gecko(&self, sha256: String) {
        self.refuse(Flavor::Gecko, &sha256);
    }

    /// JSON files for WKContentRuleListStore. Private rules stay outside the shared folder.
    pub fn webkit_files(&self, space: String) -> Result<Vec<RuleFile>, LabError> {
        self.session.filter_space(&space)?;
        self.choose()?;
        let (ready, guard) = self
            .lists
            .manager
            .webkit(self.target(Flavor::WebKit), &self.shared_rules()?)
            .map_err(|_| LabError::Filters)?;
        self.keep(guard);
        ready
            .lists
            .into_iter()
            .map(|id| {
                let path = ready.dir.join(format!("{id}.json"));
                Some(RuleFile {
                    path: path.to_str()?.into(),
                    id,
                })
            })
            .collect::<Option<_>>()
            .ok_or(LabError::Filters)
    }

    /// WebKit could not use the file with this id from `webkit_files`.
    pub fn refuse_webkit(&self, id: String) {
        self.refuse(Flavor::WebKit, &id);
    }

    /// The own rules of an isolated or protected Space as WebKit JSON, in
    /// memory only. Compile them into a temporary store that is removed when
    /// the Space locks, and never write them to a file. Empty in an ordinary
    /// Space, whose rules are already part of `webkit_files`.
    pub fn webkit_private_rules(&self, space: String) -> Result<Vec<PrivateRuleList>, LabError> {
        self.session.private_webkit_rules(&space)
    }

    /// Request a refresh. Explicit updates can override metering.
    pub fn update(&self, force: bool) {
        self.lists.manager.update(force);
    }

    /// Report connectivity and metering changes to the shared manager.
    pub fn network(&self, metered: bool, online: bool) {
        self.lists.manager.network(metered, online);
    }

    /// Blocks. Call off the main thread.
    pub fn preview(&self, url: String, trusted: bool) -> Result<FilterPreview, LabError> {
        self.session.shared_filters_only()?;
        let trust = if trusted {
            Trust::Trusted
        } else {
            Trust::Standard
        };
        lists::preview(
            self.session
                ._runtime
                .block_on(self.lists.manager.preview(url.trim(), trust)),
        )
    }
}

/// One content rule list that must not be written to a shared folder.
#[derive(Clone, Debug, uniffi::Record)]
pub struct PrivateRuleList {
    pub id: String,
    pub json: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_filters::catalog;

    /// The source tree has the layout that the apps unpack.
    fn shipped() -> String {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../resources").into()
    }

    /// Only the smallest shipped list, so compiling takes no time.
    fn root(dir: &Path) -> Arc<Session> {
        let root = Arc::new(Session::from_path(dir, None).unwrap());
        for entry in catalog().iter().filter(|e| e.on && e.id != "ubo-quick") {
            root.set_filter_list(entry.id.clone(), false).unwrap();
        }
        assert_eq!(root.filter_selection().unwrap().lists, ["ubo-quick"]);
        root
    }

    fn open(
        session: &Arc<Session>,
        data: &Path,
        ios: bool,
    ) -> Result<Arc<MobileFilters>, LabError> {
        let data = data.to_str().unwrap().into();
        MobileFilters::open(session.clone(), data, shipped(), ios)
    }

    fn check(filters: &MobileFilters, top: &str, kind: &str, url: &str) -> MobileVerdict {
        filters.check(
            String::new(),
            url.into(),
            top.into(),
            top.into(),
            kind.into(),
            "GET".into(),
        )
    }

    #[test]
    fn a_phone_blocks_by_the_settings_of_the_space_that_shows_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(dir.path());
        let child = crate::protected::tests::new_space(&root);
        // A child never creates a second store for the same folder.
        assert!(matches!(
            open(&child, dir.path(), false),
            Err(LabError::Filters)
        ));
        let filters = open(&root, dir.path(), false).unwrap();
        let (page, ad) = ("https://news.nl/", "https://ads.marker.test/banner.js");
        // Nothing is allowed before the rules are ready.
        let blocked =
            |f: &MobileFilters| matches!(check(f, page, "script", ad), MobileVerdict::Block);
        assert!(blocked(&filters));
        assert!(filters.prepare(String::new()));
        assert!(!blocked(&filters));
        root.save_rules(String::new(), "||ads.marker.test^".into())
            .unwrap();
        // The open document keeps its rules. The next one has the new ones.
        assert!(!blocked(&filters));
        assert!(matches!(
            check(&filters, page, "document", page),
            MobileVerdict::Allow
        ));
        assert!(blocked(&filters));
        root.set_site_filtering(String::new(), page.into(), false, Some(false))
            .unwrap();
        assert!(filters.prepare(String::new()) && !blocked(&filters));
        assert!(!filters.active(String::new(), page.into()));

        let private = open(&child, dir.path(), false).unwrap();
        child
            .save_rules(String::new(), "||marker-only.test^".into())
            .unwrap();
        child
            .set_site_filtering(String::new(), page.into(), false, Some(true))
            .unwrap();
        let only = "https://marker-only.test/x.js";
        assert!(private.prepare(String::new()) && blocked(&private));
        assert!(matches!(
            check(&private, page, "script", only),
            MobileVerdict::Block
        ));
        assert!(matches!(
            check(&filters, page, "script", only),
            MobileVerdict::Allow
        ));
        let document = private.document(String::new(), page.into(), page.into());
        assert!(document.main_script.is_empty() || !document.main_script.contains("marker"));
        root.lock_protected_spaces().unwrap();
        // The policy went with the key. Nothing is allowed any more.
        assert!(child.page_rules.lock().unwrap().spaces.is_empty());
        assert!(!private.prepare(String::new()));
        assert!(matches!(
            check(&private, page, "document", page),
            MobileVerdict::Stop
        ));
        assert!(matches!(
            check(&private, page, "image", page),
            MobileVerdict::Block
        ));
        assert!(filters.prepare(String::new()));
        crate::protected::tests::scan_for(dir.path(), &["marker-only"]);
    }

    #[test]
    fn each_engine_gets_files_and_a_refused_one_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(dir.path());
        let filters = open(&root, dir.path(), false).unwrap();
        // Another session on this folder shares the store.
        let local = tempfile::tempdir().unwrap();
        let second = self::root(local.path());
        let other = open(&second, dir.path(), false).unwrap();
        assert!(Arc::ptr_eq(&filters.lists, &other.lists));
        drop(other);

        let first = filters.gecko_rules(String::new()).unwrap();
        assert_eq!(sha(&first.path), first.sha256);
        let overlay: Overlay = serde_json::from_str(&first.overlay).unwrap();
        assert_eq!(overlay, root.filter_overlay("").unwrap());
        filters.refuse_gecko("not a digest".into());
        assert_eq!(
            filters.gecko_rules(String::new()).unwrap().sha256,
            first.sha256
        );
        std::fs::write(&first.path, b"damaged").unwrap();
        filters.refuse_gecko(first.sha256.clone());
        let next = filters.gecko_rules(String::new()).unwrap();
        assert!(next.generation > first.generation);
        assert_eq!(sha(&next.path), next.sha256);
    }

    #[test]
    fn webkit_gets_the_rules_of_a_private_space_only_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let root = root(dir.path());
        root.save_rules(String::new(), "||shared.test^".into())
            .unwrap();
        let child = crate::protected::tests::new_space(&root);
        let filters = open(&root, dir.path(), true).unwrap();
        let phone = open(&child, dir.path(), true).unwrap();
        child
            .save_rules(String::new(), "||marker-only.test^".into())
            .unwrap();
        let files = phone.webkit_files(String::new());
        if mellow_blocking::webkit_lists(filters.target(Flavor::WebKit), &[], "||a.test^").is_err()
        {
            // The core can't convert rules yet. Then there is nothing to use.
            assert!(matches!(files, Err(LabError::Filters)));
            return;
        }
        let files = files.unwrap();
        assert!(!files.is_empty());
        for file in &files {
            assert_eq!(sha(&file.path), file.id);
        }
        phone.refuse_webkit(files[0].id.clone());
        let next = phone.webkit_files(String::new()).unwrap();
        assert!(!next.is_empty());
        // Its own rules come separately and in memory.
        let own = phone.webkit_private_rules(String::new()).unwrap();
        assert!(own.iter().any(|list| list.json.contains("marker-only")));
        assert!(
            filters
                .webkit_private_rules(String::new())
                .unwrap()
                .is_empty()
        );
        crate::protected::tests::scan_for(dir.path(), &["marker-only"]);
        root.lock_protected_spaces().unwrap();
        for denied in [
            phone.webkit_private_rules(String::new()).err(),
            phone.webkit_files(String::new()).err(),
            phone.gecko_rules(String::new()).err(),
        ] {
            assert!(matches!(denied, Some(LabError::Locked)));
        }
    }

    fn sha(path: &str) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(std::fs::read(path).unwrap());
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn a_digest_is_exactly_64_hex_digits() {
        assert_eq!(digest(&"0a".repeat(32)), Some([10; 32]));
        for bad in [
            "",
            "0a",
            &"zz".repeat(32),
            &"é".repeat(32),
            &"+1".repeat(33),
        ] {
            assert_eq!(digest(bad), None, "{bad}");
        }
    }
}
