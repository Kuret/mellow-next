//! Filter settings. The ordinary stream holds what every Space shares. An
//! isolated or protected Space reads that, and keeps its own switch, sites
//! and rules in its own encrypted stream. Only that Space's session can
//! reach them: the ordinary session refuses its identifier.
mod capabilities;
mod lists;
mod merge;
mod mobile;
mod review;
pub(crate) mod site;
#[cfg(test)]
mod tests;
use crate::{LabError, Session, navigation::space_id};
pub use capabilities::*;
pub(crate) use lists::Lists;
use mellow_address::filtering::{Overlay, SiteRule};
use mellow_blocking::{Summary, Trust};
use mellow_model::{Command, FilterEdit, Filters, HOME, Id, Model};
pub(crate) use mobile::PageRules;
pub use mobile::{MobileFilters, PrivateRuleList};
pub(crate) use review::{resolve, reviews};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

pub(crate) const RULES_LIMIT: usize = 48 * 1024;
const LINE_LIMIT: usize = 4096;
/// A command may be 32 KiB as JSON. Its sealed form stays within 64 KiB.
const COMMAND_LIMIT: usize = 32 * 1024;
const SITE_LIMIT: usize = 2000;
/// A helper accepts 256 KiB for an update. Leave room for the digests of the
/// lists and the envelope around this.
const OVERLAY_LIMIT: usize = 256 * 1024 - 2560;
/// Device-only record of filter edits that need no review (again).
const DONE: u32 = 49;

/// One row of the catalogue or of the owner's own lists.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterList {
    pub id: String,
    /// `Custom` for the owner's own lists, otherwise the name of a Group.
    pub group: String,
    pub name: String,
    pub url: String,
    pub home: String,
    pub on: bool,
    pub trusted: bool,
    pub rules: u32,
    pub updated: Option<i64>,
    pub updating: bool,
    /// Text for the owner.
    pub error: Option<String>,
    /// The line of the list that `error` is about, counted from one.
    pub error_line: Option<u32>,
}

/// A site switch belonging to this Space or inherited from the ordinary stream.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterSite {
    pub host: String,
    pub exact: bool,
    pub on: bool,
    /// Set in this isolated or protected Space, not inherited.
    pub own: bool,
}

/// Editable settings and effective switches for one Space.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterSettings {
    pub enabled: bool,
    /// None follows the global switch.
    pub space_enabled: Option<bool>,
    /// Empty in an isolated or protected Space, which cannot change lists.
    pub lists: Vec<FilterList>,
    pub sites: Vec<FilterSite>,
    /// Only the rules this Space can edit.
    pub rules: String,
    pub rules_trusted: bool,
    /// The cookie question has not been answered on this device.
    pub offer_cookie_lists: bool,
}

/// What decided whether blocking is on for a page.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum FilterSource {
    /// The switch for every Space.
    Global,
    /// This Space's own switch.
    Space,
    /// The entry that `set_site_filtering` changes with `exact` false.
    Site,
    /// The entry for one host, changed with `exact` true.
    Host,
}

/// What the shield shows for a page.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct PageFilter {
    /// The registrable domain. For an IP address, `localhost` or a name
    /// without a domain this is the host itself.
    pub site: String,
    /// The page's own host, when a separate choice for it makes sense.
    pub host: Option<String>,
    /// Whether blocking is on for this page.
    pub on: bool,
    pub decided_by: FilterSource,
    /// The saved choice for the site, if any.
    pub site_on: Option<bool>,
    /// The saved choice for only this host, if any. It wins over the site.
    pub host_on: Option<bool>,
}

/// One rejected line of custom rules, numbered from one.
#[derive(Clone, Debug, uniffi::Record)]
pub struct RuleError {
    pub line: u32,
    pub reason: String,
}

/// Summary of a candidate list before it is added.
#[derive(Clone, Debug, uniffi::Record)]
pub struct FilterPreview {
    pub url: String,
    pub title: String,
    pub home: Option<String>,
    pub bytes: u64,
    pub network: u32,
    pub cosmetic: u32,
    pub scriptlets: u32,
    pub needs_trust: u32,
    pub unsupported: u32,
    pub sample: Vec<String>,
}

/// A mobile request decision, with replacement bytes only from the shipped library.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum MobileVerdict {
    Allow,
    Block,
    Stop,
    Rewrite { url: String },
    Replace { mime: String, body: Vec<u8> },
}

/// Content for one document in Android WebView or WKWebView.
#[derive(Clone, Debug, uniffi::Record)]
pub struct MobileDocument {
    pub main_script: String,
    pub isolated_script: String,
    pub generic: bool,
}

/// One complete WebKit content rule list and its digest-based identifier.
#[derive(Clone, Debug, uniffi::Record)]
pub struct RuleFile {
    pub id: String,
    pub path: String,
}

/// What GeckoView's extension loads: the base file and the overlay as JSON.
#[derive(Clone, Debug, uniffi::Record)]
pub struct GeckoRules {
    pub generation: u64,
    pub sha256: String,
    pub path: String,
    pub overlay: String,
}

/// Nothing changed, so nothing is written. This never reaches a caller.
#[derive(Debug, thiserror::Error)]
#[error("No change.")]
struct Unchanged;

#[derive(Default, Serialize, Deserialize)]
struct Done(VecDeque<Id>);

impl Done {
    fn add(&mut self, op: Id) {
        if !op.is_nil() && !self.0.contains(&op) {
            self.0.push_back(op);
            if self.0.len() > 1000 {
                self.0.pop_front();
            }
        }
    }
}

/// The revision this edit replaces. An own edit that the owner replaced
/// before it lost to another device must not come back as a question.
fn replaced(edit: &FilterEdit) -> Option<Id> {
    match edit {
        FilterEdit::Enabled { prior, .. }
        | FilterEdit::RulesTrusted { prior, .. }
        | FilterEdit::Space { prior, .. } => Some(*prior),
        FilterEdit::List { prior, .. }
        | FilterEdit::Source { prior, .. }
        | FilterEdit::Site { prior, .. } => *prior,
        FilterEdit::Rules { .. } => None,
    }
}

fn switch(model: &Model, space: Id) -> Result<Option<bool>, LabError> {
    Ok(model
        .spaces
        .get(&space)
        .ok_or(LabError::Space)?
        .filters
        .value)
}

fn rule_text(filters: &Filters) -> String {
    let lines: Vec<_> = filters
        .rules
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    lines.join("\n")
}

fn rule_bytes(lines: &[mellow_model::RuleLine]) -> usize {
    lines.iter().map(|line| line.text.len()).sum::<usize>() + lines.len().saturating_sub(1)
}

/// One entry per key. A Space's own entry replaces an inherited one.
fn site_entries<'a>(
    own: &'a Filters,
    shared: Option<&'a Filters>,
) -> BTreeMap<&'a str, (bool, bool)> {
    let mut entries = BTreeMap::new();
    for (filters, mine) in shared.map(|f| (f, false)).into_iter().chain([(own, true)]) {
        for (key, field) in &filters.sites {
            if let Some(on) = field.value {
                entries.insert(key.as_str(), (on, mine));
            }
        }
    }
    entries
}

fn overlay(model: &Model, space: Id, shared: Option<&Model>) -> Result<Overlay, LabError> {
    let own = &model.filters;
    let base = shared.map_or(own, |m| &m.filters);
    let enabled = switch(model, space)?.unwrap_or(base.enabled.value);
    let mut sites: Vec<_> = site_entries(own, shared.map(|m| &m.filters))
        .into_iter()
        .map(|(key, (on, _))| {
            let host = key.strip_prefix('=');
            SiteRule {
                host: host.unwrap_or(key).into(),
                exact: host.is_some(),
                on,
            }
        })
        .collect();
    sites.sort_by(|a, b| (&a.host, a.exact).cmp(&(&b.host, b.exact)));
    // One flag covers the whole text. Rules from a part that isn't trusted
    // must never gain privileged resources through the other part.
    let parts: Vec<_> = [shared.map(|m| &m.filters), Some(own)]
        .into_iter()
        .flatten()
        .filter(|part| !part.rules.is_empty())
        .collect();
    let trusted = !parts.is_empty() && parts.iter().all(|part| part.rules_trusted.value);
    let rules: Vec<_> = parts.into_iter().map(rule_text).collect();
    let result = Overlay {
        enabled,
        sites,
        rules: rules.join("\n"),
        trusted,
    };
    let size = serde_json::to_vec(&result)
        .map_err(|_| LabError::Filters)?
        .len();
    if size > OVERLAY_LIMIT || result.rules.len() > RULES_LIMIT || result.sites.len() > SITE_LIMIT {
        return Err(LabError::FiltersTooLarge);
    }
    Ok(result)
}

impl Session {
    /// This Space and, for a child, the ordinary settings it builds on. Both
    /// must be unlocked: without them nothing says what a page may load.
    fn filter_models(&self) -> Result<(Arc<Model>, Option<Arc<Model>>), LabError> {
        let own = self
            .visible_snapshot()
            .model
            .clone()
            .ok_or(LabError::Locked)?;
        let shared = match &self.vault {
            None => None,
            Some(vault) => Some(
                vault
                    .upgrade()
                    .and_then(|client| client.snapshot().model.clone())
                    .ok_or(LabError::Locked)?,
            ),
        };
        Ok((own, shared))
    }

    pub(crate) fn filter_space(&self, space: &str) -> Result<Id, LabError> {
        // A child holds one Space. Shells know it by its partition.
        let id = space_id(space)?;
        if self.is_isolated() && id == self.files.binding.stream.scope {
            return Ok(HOME);
        }
        Ok(id)
    }

    fn shared_filters_only(&self) -> Result<(), LabError> {
        if self.is_isolated() {
            return Err(LabError::FilterScope);
        }
        Ok(())
    }

    /// Prepare against the newest model, under its write lock. An edit that
    /// would not change anything writes no command.
    fn edit_filters(
        &self,
        prepare: impl FnOnce(&Model) -> Result<Vec<FilterEdit>, LabError>,
    ) -> Result<(), LabError> {
        let (_, shared) = self.filter_models()?;
        let result = self.client.edit_list_with(DONE, |model, done: &mut Done| {
            let edits = prepare(model)?;
            if edits.is_empty() {
                anyhow::bail!(Unchanged);
            }
            let commands: Vec<_> = edits.into_iter().map(Command::Filter).collect();
            let mut next = model.clone();
            for command in &commands {
                next.apply(Id::new_v4(), command)?;
            }
            // Refuse what a helper could not load. A smaller set may always
            // be saved, even while the total is still over the limit.
            if weight(&next) > weight(model) {
                overlay(&next, HOME, shared.as_deref())?;
            }
            for command in &commands {
                if let Command::Filter(edit) = command
                    && let Some(op) = replaced(edit)
                {
                    done.add(op);
                }
            }
            Ok(commands)
        });
        match result {
            Ok(_) => Ok(()),
            Err(error) if error.is::<Unchanged>() => Ok(()),
            Err(error) => Err(match error.downcast() {
                Ok(error) => error,
                Err(_) if self.is_locked() => LabError::Locked,
                Err(_) => LabError::Save,
            }),
        }
    }

    /// Keep private text only while this Space is open. Locking clears it
    /// after it takes the model away, so this can't leave a copy behind.
    fn remember_rules(&self, text: String) {
        let mut shown = self.rules_shown.lock().unwrap_or_else(|e| e.into_inner());
        if self.client.snapshot().model.is_some() {
            *shown = Some(text);
        }
    }

    pub(crate) fn forget_filters(&self) {
        *self.rules_shown.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.page_rules.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
    }

    /// Zero while the ordinary settings are at their defaults.
    pub(crate) fn inherited_filters(&self) -> u64 {
        let Some(vault) = self.vault.as_ref().and_then(|v| v.upgrade()) else {
            return 0;
        };
        let snapshot = vault.snapshot();
        let mut cached = self
            .inherited_filters
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((at, token)) = *cached
            && at == snapshot.changed_at
        {
            return token;
        }
        let token = match snapshot.model.as_ref().map(|m| &m.filters) {
            Some(filters) if *filters != Filters::default() => {
                let mut hash = DefaultHasher::new();
                filters.enabled.revision.hash(&mut hash);
                filters.rules_trusted.revision.hash(&mut hash);
                for line in &filters.rules {
                    line.id.hash(&mut hash);
                }
                for (key, field) in &filters.sites {
                    (key, field.revision).hash(&mut hash);
                }
                hash.finish() | 1
            }
            _ => 0,
        };
        *cached = Some((snapshot.changed_at, token));
        token
    }

    /// Resolves after any change that can affect this Space's filters,
    /// including an inherited one. Create it before reading the settings.
    pub fn filters_changed(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut own = self.client.subscribe();
        let mut shared = self
            .vault
            .as_ref()
            .and_then(|vault| vault.upgrade())
            .map(|client| client.subscribe());
        async move {
            match &mut shared {
                None => {
                    let _ = own.changed().await;
                }
                Some(shared) => tokio::select! {
                    _ = own.changed() => (),
                    _ = shared.changed() => (),
                },
            }
        }
    }

    /// Combine inherited settings with this Space’s private switches, sites and rules in memory.
    pub fn filter_overlay(&self, space: &str) -> Result<Overlay, LabError> {
        let (own, shared) = self.filter_models()?;
        overlay(&own, self.filter_space(space)?, shared.as_deref())
    }

    /// `opened` is the text before the owner edited it. Without it, use the
    /// text a screen last received.
    fn save_rules_using(
        &self,
        space: String,
        opened: Option<&str>,
        text: &str,
        inspect: impl Fn(&str, Trust) -> Summary,
    ) -> Result<Vec<RuleError>, LabError> {
        let (own, _) = self.filter_models()?;
        switch(&own, self.filter_space(&space)?)?;
        let trust = if own.filters.rules_trusted.value {
            Trust::Trusted
        } else {
            Trust::Standard
        };
        let (lines, errors) = merge::usable(text, |text| inspect(text, trust))?;
        let shown = self
            .rules_shown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let base = opened.map(str::to_owned).or(shown);
        self.edit_filters(|model| {
            let current = &model.filters.rules;
            let base = base.unwrap_or_else(|| rule_text(&model.filters));
            let edits = merge::edits(current, &merge::split(&base), &lines)?;
            let mut size = rule_bytes(current) as i64;
            size += edits
                .iter()
                .map(|edit| merge::growth(current, edit))
                .sum::<i64>();
            if size > RULES_LIMIT as i64 + 1 {
                return Err(LabError::RulesTooLong);
            }
            Ok(edits)
        })?;
        self.remember_rules(lines.join("\n"));
        Ok(errors)
    }
}

fn weight(model: &Model) -> usize {
    let sites = model
        .filters
        .sites
        .iter()
        .filter(|(_, f)| f.value.is_some());
    rule_bytes(&model.filters.rules) + sites.map(|(key, _)| key.len() + 48).sum::<usize>()
}

#[uniffi::export]
impl Session {
    /// Return the effective settings visible in this unlocked Space.
    pub fn filter_settings(&self, space: String) -> Result<FilterSettings, LabError> {
        let (own, shared) = self.filter_models()?;
        let space = self.filter_space(&space)?;
        let space_enabled = switch(&own, space)?;
        let base = shared.as_ref().unwrap_or(&own);
        let mut sites: Vec<_> = site_entries(&own.filters, shared.as_ref().map(|m| &m.filters))
            .into_iter()
            .map(|(key, (on, mine))| {
                let host = key.strip_prefix('=');
                FilterSite {
                    host: host.unwrap_or(key).into(),
                    exact: host.is_some(),
                    on,
                    own: mine && shared.is_some(),
                }
            })
            .collect();
        sites.sort_by(|a, b| (&a.host, a.exact).cmp(&(&b.host, b.exact)));
        let rules = rule_text(&own.filters);
        self.remember_rules(rules.clone());
        let lists = if shared.is_none() {
            self.filter_rows(&own)
        } else {
            vec![]
        };
        Ok(FilterSettings {
            enabled: base.filters.enabled.value,
            space_enabled,
            offer_cookie_lists: shared.is_none() && self.offer_cookie_lists(&own),
            lists,
            sites,
            rules,
            rules_trusted: own.filters.rules_trusted.value,
        })
    }

    /// The site of a page, and whether blocking is on for it in this Space.
    /// None for an address without a site, such as about:blank, and while
    /// this Space is locked.
    pub fn filter_site(&self, space: String, url: String) -> Option<PageFilter> {
        let page = site::Page::parse(&url)?;
        let (own, shared) = self.filter_models().ok()?;
        let space_on = switch(&own, self.filter_space(&space).ok()?).ok()?;
        let base = shared.as_ref().unwrap_or(&own);
        let entries = site_entries(&own.filters, shared.as_ref().map(|m| &m.filters));
        let saved = |exact| entries.get(page.key(exact).as_str()).map(|entry| entry.0);
        let narrow = page.domain.is_some();
        let host_on = narrow.then(|| saved(true)).flatten();
        let (on, decided_by) = if let Some(on) = host_on {
            (on, FilterSource::Host)
        } else if let Some(on) = page.keys().find_map(|key| entries.get(key.as_ref())) {
            (on.0, FilterSource::Site)
        } else if let Some(on) = space_on {
            (on, FilterSource::Space)
        } else {
            (base.filters.enabled.value, FilterSource::Global)
        };
        Some(PageFilter {
            on,
            decided_by,
            site_on: saved(false),
            host_on,
            host: (host_on.is_some() || page.domain.as_ref().is_some_and(|d| *d != page.host))
                .then(|| page.host.clone()),
            site: page.domain.unwrap_or(page.host),
        })
    }

    /// Change the global switch for Spaces without an override.
    pub fn set_filtering(&self, on: bool) -> Result<(), LabError> {
        self.shared_filters_only()?;
        self.edit_filters(|model| {
            let field = &model.filters.enabled;
            Ok((field.value != on)
                .then_some(FilterEdit::Enabled {
                    prior: field.revision,
                    on,
                })
                .into_iter()
                .collect())
        })
    }

    /// Override filtering for one Space or clear its override with None.
    pub fn set_space_filtering(&self, space: String, on: Option<bool>) -> Result<(), LabError> {
        let id = self.filter_space(&space)?;
        self.edit_filters(|model| {
            let field = &model.spaces.get(&id).ok_or(LabError::Space)?.filters;
            Ok((field.value != on)
                .then_some(FilterEdit::Space {
                    id,
                    prior: field.revision,
                    on,
                })
                .into_iter()
                .collect())
        })
    }

    /// `url` is the page. `on` is None to remove the entry.
    pub fn set_site_filtering(
        &self,
        space: String,
        url: String,
        exact: bool,
        on: Option<bool>,
    ) -> Result<(), LabError> {
        let id = self.filter_space(&space)?;
        let page = site::Page::parse(&url).ok_or(LabError::Address)?;
        let site = page.key(exact);
        if !page.storable(exact) {
            return Err(LabError::Address);
        }
        self.edit_filters(|model| {
            switch(model, id)?;
            let sites = &model.filters.sites;
            let current = sites.get(&site);
            let value = current.and_then(|field| field.value);
            if value == on {
                return Ok(vec![]);
            }
            let used = sites.values().filter(|field| field.value.is_some()).count();
            if value.is_none() && used >= SITE_LIMIT {
                return Err(LabError::TooManySites);
            }
            Ok(vec![FilterEdit::Site {
                prior: current.map(|field| field.revision),
                site,
                on,
            }])
        })
    }

    /// Saves every usable line and returns the others. Lines that changed on
    /// another device since `filter_settings` last returned stay as they are.
    pub fn save_rules(&self, space: String, text: String) -> Result<Vec<RuleError>, LabError> {
        self.save_rules_using(space, None, &text, mellow_blocking::inspect)
    }

    /// The same for an editor that stays open while the settings behind it
    /// refresh. `opened` is the text the owner started from.
    pub fn save_edited_rules(
        &self,
        space: String,
        opened: String,
        text: String,
    ) -> Result<Vec<RuleError>, LabError> {
        self.save_rules_using(space, Some(&opened), &text, mellow_blocking::inspect)
    }

    /// Grant or revoke privileged resources for this Space’s own rules.
    pub fn set_rules_trusted(&self, space: String, on: bool) -> Result<(), LabError> {
        let id = self.filter_space(&space)?;
        self.edit_filters(|model| {
            switch(model, id)?;
            let field = &model.filters.rules_trusted;
            Ok((field.value != on)
                .then_some(FilterEdit::RulesTrusted {
                    prior: field.revision,
                    on,
                })
                .into_iter()
                .collect())
        })
    }
}
