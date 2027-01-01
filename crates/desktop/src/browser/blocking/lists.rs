//! **Lists and rules**: the catalogue, the owner's own lists and the sites
//! where blocking is off. An isolated Space shows only what it adds itself.
use super::*;
use mellow_filters::FetchError;
use mellow_session::FilterList;
use std::{future::Future, pin::Pin};

pub(in super::super) const CUSTOM: &str = "Custom";
/// In display order, with the names that the session uses.
const GROUPS: [(&str, &str); 9] = [
    ("BuiltIn", "Built-in"),
    ("Ads", "Ads"),
    ("Privacy", "Privacy"),
    ("Malware", "Malware"),
    ("Cookies", "Cookie notices"),
    ("Annoyances", "Annoyances"),
    ("Multipurpose", "Multipurpose"),
    ("Regional", "Regional"),
    (CUSTOM, "Your lists"),
];

type Checked = Result<mellow_filters::Preview, FetchError>;

/// The list manager behind this screen, with the same signatures. The session
/// tells it which lists to use and reports what it downloaded.
pub(in super::super) trait Source: Send + Sync {
    fn update(&self, force: bool);
    fn preview(&self, url: String) -> Pin<Box<dyn Future<Output = Checked> + Send + '_>>;
}

impl Source for mellow_filters::Manager {
    fn update(&self, force: bool) {
        self.update(force);
    }
    fn preview(&self, url: String) -> Pin<Box<dyn Future<Output = Checked> + Send + '_>> {
        // The owner picks the trust level after this. Until then it has none.
        Box::pin(async move { self.preview(&url, Default::default()).await })
    }
}

#[derive(Default)]
pub(in super::super) struct Lists {
    pub source: Option<Arc<dyn Source>>,
    /// Waits here until the owner has answered the note about the old rules.
    data: Option<std::path::PathBuf>,
    manager: Option<Arc<mellow_filters::Manager>>,
    /// The rules that WebKit was last asked to compile in the background.
    #[cfg(target_os = "linux")]
    ahead: Option<u64>,
}

impl Lists {
    pub fn update(&self) {
        if let Some(source) = &self.source {
            source.update(true);
        }
    }
}

/// What a list contains, for the owner to judge before adding it.
#[derive(Clone)]
pub(in super::super) struct Offer {
    pub url: String,
    pub title: String,
    detail: String,
}

/// Menus compare actions by their text. An offer is known by its address.
impl std::fmt::Debug for Offer {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Offer({})", self.url)
    }
}

pub(in super::super) fn count(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn rules(n: u32) -> String {
    format!("{} {}", count(n), if n == 1 { "rule" } else { "rules" })
}

fn size(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    }
}

/// How long ago a list was updated, in the words of a person.
fn age(updated: i64, now: i64) -> String {
    let minutes = (now - updated).max(0) / 60;
    match minutes {
        0..=1 => "just now".into(),
        2..=59 => format!("{minutes} minutes ago"),
        60..=119 => "1 hour ago".into(),
        120..=1439 => format!("{} hours ago", minutes / 60),
        1440..=2879 => "yesterday".into(),
        _ => format!("{} days ago", minutes / 1440),
    }
}

fn reason(error: FetchError) -> String {
    let text = match error {
        FetchError::Directive { line } => {
            return format!(
                "Line {line} of this list has a condition or include that Mellow Next can’t read"
            );
        }
        FetchError::Offline => "Couldn’t reach the server",
        FetchError::Address => "The address must start with https:// and must be public",
        FetchError::Refused => "The server refused the download",
        FetchError::TooLarge => "The list is too large",
        FetchError::NotAList => "No filter list was found at this address",
        FetchError::Shrunk => "The list lost most of its rules, so the earlier copy stays in use",
    };
    text.into()
}

fn detail(list: &FilterList, now: i64) -> String {
    let mut parts = vec![];
    if list.updating {
        parts.push("Updating…".to_owned());
    } else if let Some(error) = &list.error {
        parts.push(error.clone());
    }
    if list.rules > 0 {
        parts.push(rules(list.rules));
    }
    match list.updated {
        Some(at) => parts.push(format!("Updated {}", age(at, now))),
        None if list.rules > 0 && list.group != CUSTOM => {
            parts.push("Came with Mellow Next".into());
        }
        None if list.on && list.error.is_none() && !list.updating => {
            parts.push("Not downloaded yet".into());
        }
        None => {}
    }
    parts.join(" · ")
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Browser {
    /// Open the one list manager of this process, before any page. It starts
    /// no download and compiles nothing yet.
    pub(in super::super) fn start_lists(&mut self, data: std::path::PathBuf) {
        self.blocker.lists.data = Some(data);
        if self.blocker.migration.is_none() {
            self.open_lists();
        }
    }

    pub(super) fn open_lists(&mut self) {
        let Some(data) = self.blocker.lists.data.take() else {
            return;
        };
        let opened = mellow_filters::shipped().and_then(|shipped| {
            let manager = mellow_filters::Manager::open(&data, &shipped.lists)?;
            Ok((manager, shipped.library))
        });
        match opened {
            Ok((manager, library)) => {
                mellow_host::install_rules(manager.clone(), library);
                self.blocker.lists.source = Some(manager.clone());
                self.blocker.lists.manager = Some(manager);
                self.attach_lists();
            }
            Err(error) => eprintln!("Couldn’t open the filter lists. {error:#}"),
        }
    }

    /// WebKit needs seconds to compile the lists. Start with that before the
    /// first WebKit tab, but never hold up the first frame for it.
    #[cfg(target_os = "linux")]
    pub(in super::super) fn compile_ahead(&mut self) {
        if !self.drawn || self.blocker.lists.manager.is_none() {
            return;
        }
        let current = mellow_host::rules_generation();
        if self.blocker.lists.ahead.replace(current) != Some(current) {
            // A tab compiles for itself, and says so, when this fails.
            let _ = mellow_host::compile_webkit_ahead();
        }
    }

    /// The same on a Mac, where WebKit compiles inside this process.
    #[cfg(target_os = "macos")]
    pub(in super::super) fn compile_ahead(&mut self) {
        if !self.drawn {
            return;
        }
        #[cfg(feature = "mac-webkit-tabs")]
        if let Some(main) = objc2::MainThreadMarker::new() {
            self.storage.prepare_ahead(main);
        }
    }

    /// The ordinary session chooses the lists. A profile switch replaces it.
    pub(in super::super) fn attach_lists(&self) {
        if let Some(manager) = &self.blocker.lists.manager
            && let Some(core) = self.ordinary_core()
            && let Err(error) = core.attach_filter_lists(manager.clone())
        {
            eprintln!("Couldn’t connect the filter lists. {error}");
        }
    }

    fn all_lists(&self) -> Vec<FilterList> {
        self.filters()
            .map(|filters| filters.lists.clone())
            .unwrap_or_default()
    }

    pub(super) fn list_panel(&self, id: &str) -> Option<Panel> {
        let list = self.all_lists().into_iter().find(|list| list.id == id)?;
        Some(if list.group == CUSTOM {
            Panel::FilterList(list.id)
        } else {
            Panel::FilterGroup(list.group)
        })
    }

    pub(in super::super) fn filter_items(&self) -> Vec<Entry> {
        let mut v = vec![];
        let Some(filters) = self.filters() else {
            v.push(Entry::new(
                "arrow-left",
                "Settings",
                Op::Menu(Panel::Settings),
            ));
            return v;
        };
        let isolated = self.core.is_isolated();
        if isolated {
            v.push(
                Entry::new(
                    "shield",
                    "Blocking in this Space",
                    Op::Menu(Panel::SpaceFilter),
                )
                .hint(self.space_filter_hint()),
            );
        } else {
            v.push(
                Entry::new(
                    "shield",
                    "Block ads and trackers",
                    Op::Filter(Action::Everywhere(!filters.enabled)),
                )
                .switch(filters.enabled),
            );
            if filters.offer_cookie_lists {
                v.push(
                    Entry::new(
                        "eye-off",
                        "Hide cookie notices?",
                        Op::Menu(Panel::CookieLists),
                    )
                    .hint("›"),
                );
            }
            let lists = self.all_lists();
            let mut first = true;
            for (group, name) in GROUPS {
                let all = lists.iter().filter(|list| list.group == group).count();
                if all == 0 {
                    continue;
                }
                let on = lists
                    .iter()
                    .filter(|list| list.group == group && list.on)
                    .count();
                let entry = Entry::new(
                    "library",
                    name,
                    Op::Menu(Panel::FilterGroup(group.to_owned())),
                )
                .hint(format!("{on} of {all}  ›"));
                v.push(if first { entry.gap() } else { entry });
                first = false;
            }
            v.push(Entry::new("plus", "Add a list…", Op::Sheet(Sheet::AddList)).gap());
            if self.blocker.lists.source.is_some() {
                let busy = lists.iter().any(|list| list.updating);
                let last = lists
                    .iter()
                    .filter(|list| list.on)
                    .filter_map(|list| list.updated)
                    .max();
                v.push(
                    Entry::new("refresh-cw", "Update now", Op::Filter(Action::Update)).hint(
                        if busy {
                            "Updating…".to_owned()
                        } else {
                            last.map(|at| age(at, now())).unwrap_or_default()
                        },
                    ),
                );
            }
        }
        let lines = filters
            .rules
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim().starts_with('!'))
            .count() as u32;
        v.push(
            Entry::new("pencil", "My rules…", Op::Sheet(Sheet::Rules))
                .gap()
                .hint(if lines == 0 {
                    String::new()
                } else {
                    rules(lines)
                }),
        );
        let off = filters.sites.iter().filter(|site| !site.on).count();
        v.push(
            Entry::new(
                "globe",
                "Sites where blocking is off",
                Op::Menu(Panel::FilterSites),
            )
            .hint(format!("{off}  ›")),
        );
        v.push(
            if isolated {
                Entry::new(
                    "arrow-left",
                    "Space settings",
                    Op::Menu(Panel::Space(self.sidebar.space_id.clone())),
                )
            } else {
                Entry::new("arrow-left", "Settings", Op::Menu(Panel::Settings))
            }
            .gap(),
        );
        v
    }

    pub(in super::super) fn filter_header(&self) -> (String, String) {
        if self.filters().is_none() {
            return (
                "Lists and rules".into(),
                "Couldn’t read the blocking settings. Pages use the last rules that worked.".into(),
            );
        }
        if self.core.is_isolated() {
            return (
                "Only in this Space".into(),
                "This Space uses the lists and rules of your ordinary Spaces. What you add here stays in this Space.".into(),
            );
        }
        let detail = if self.blocker.lists.source.is_none() {
            "Couldn’t open the lists on this device. Pages use the rules that came with Mellow Next. You can still turn blocking off for a site.".into()
        } else {
            match self
                .all_lists()
                .iter()
                .filter(|list| list.on && list.error.is_some())
                .count()
            {
                0 => "Changes apply to pages you open from now on.".into(),
                1 => "1 list couldn’t be updated. Its last copy stays in use.".into(),
                n => format!("{n} lists couldn’t be updated. Their last copies stay in use."),
            }
        };
        ("Lists and rules".into(), detail)
    }

    pub(in super::super) fn group_items(&self, group: &str) -> Vec<Entry> {
        let now = now();
        let mut v: Vec<_> = self
            .all_lists()
            .iter()
            .filter(|list| list.group == group)
            .map(|list| {
                let note = detail(list, now);
                if group == CUSTOM {
                    Entry::new(
                        "library",
                        list.name.clone(),
                        Op::Menu(Panel::FilterList(list.id.clone())),
                    )
                    .hint(if list.on { "On  ›" } else { "Off  ›" })
                } else {
                    Entry::new(
                        "library",
                        list.name.clone(),
                        Op::Filter(Action::List(list.id.clone(), !list.on)),
                    )
                    .switch(list.on)
                }
                .note(note)
                .spoken()
            })
            .collect();
        if group == CUSTOM {
            v.push(Entry::new("plus", "Add a list…", Op::Sheet(Sheet::AddList)));
        }
        v.push(Entry::new(
            "arrow-left",
            "Lists and rules",
            Op::Menu(Panel::Filters),
        ));
        v
    }

    pub(in super::super) fn group_header(&self, group: &str) -> (String, String) {
        let name = GROUPS
            .iter()
            .find(|(id, _)| *id == group)
            .map_or(group, |(_, name)| name);
        let detail = match group {
            "Cookies" => {
                "These lists hide cookie notices. They don’t answer them, and a few sites stop working without an answer."
            }
            "Malware" => "These lists can also stop a dangerous page before it opens.",
            _ => "",
        };
        (name.into(), detail.into())
    }

    pub(in super::super) fn list_items(&self, id: &str) -> Vec<Entry> {
        let mut v = vec![];
        if let Some(list) = self.all_lists().into_iter().find(|list| list.id == id) {
            v.push(
                Entry::new(
                    "library",
                    "Use this list",
                    Op::Filter(Action::List(list.id.clone(), !list.on)),
                )
                .switch(list.on),
            );
            v.push(Entry::new("link", "Copy address", Op::Copy(list.url)));
            v.push(
                Entry::new(
                    "trash-2",
                    "Remove list",
                    Op::Filter(Action::Remove(list.id)),
                )
                .danger(),
            );
        }
        v.push(
            Entry::new(
                "arrow-left",
                "Your lists",
                Op::Menu(Panel::FilterGroup(CUSTOM.into())),
            )
            .gap(),
        );
        v
    }

    pub(in super::super) fn list_header(&self, id: &str) -> (String, String) {
        let Some(list) = self.all_lists().into_iter().find(|list| list.id == id) else {
            return ("List removed".into(), String::new());
        };
        let trust = if list.trusted { "Trusted" } else { "Standard" };
        let info = format!("{trust} · {}\n{}", detail(&list, now()), list.url);
        (list.name, info)
    }

    pub(in super::super) fn site_items(&self) -> Vec<Entry> {
        let Some(filters) = self.filters() else {
            return vec![];
        };
        let isolated = self.core.is_isolated();
        let mut off: Vec<_> = filters.sites.iter().filter(|site| !site.on).collect();
        off.sort_by(|a, b| b.own.cmp(&a.own).then_with(|| a.host.cmp(&b.host)));
        let mut v: Vec<_> = off
            .into_iter()
            .map(|site| site_entry(site, isolated))
            .collect();
        v.push(Entry::new(
            "arrow-left",
            if isolated {
                "Only in this Space"
            } else {
                "Lists and rules"
            },
            Op::Menu(Panel::Filters),
        ));
        v
    }

    pub(in super::super) fn site_list_header(&self) -> (String, String) {
        let detail = if self.site_items().len() > 1 {
            "Choose a site to block ads and trackers there again."
        } else {
            "Blocking is on for every site. If a site doesn’t work, open the shield on its page."
        };
        ("Sites where blocking is off".into(), detail.into())
    }

    /// Download a list once to show what is in it. Nothing is added yet.
    pub(super) fn check_list(&mut self, url: String, at: Pos, cx: &mut Cx) {
        let started = Instant::now();
        self.popup(Panel::CheckList(Checking::Busy(started)), at);
        let Some(source) = self.blocker.lists.source.clone() else {
            self.popup(Panel::CheckList(Checking::Failed(url, None)), at);
            return;
        };
        let core = self.core.clone();
        let address = url.clone();
        let worker = cx.background_executor().spawn(async move {
            // The downloader needs a Tokio reactor, which GPUI has not.
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| FetchError::Offline)?
                .block_on(source.preview(address))
        });
        cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |this, cx| {
                // A closed menu means the owner no longer wants to know.
                if !Arc::ptr_eq(&core, &this.core)
                    || this.sidebar.locked
                    || !matches!(&this.menu, Some((Panel::CheckList(Checking::Busy(id)), _)) if *id == started)
                {
                    return;
                }
                this.popup(
                    match result {
                        Ok(preview) => Panel::NewList(Arc::new(Offer::from(preview)), false),
                        Err(error) => Panel::CheckList(Checking::Failed(url, Some(error))),
                    },
                    at,
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[derive(Clone, Debug)]
pub(in super::super) enum Checking {
    Busy(Instant),
    /// Without a reason, this device has no list store to ask.
    Failed(String, Option<FetchError>),
}

impl Checking {
    pub fn header(&self) -> (String, String) {
        match self {
            Self::Busy(_) => ("Checking the list…".into(), String::new()),
            Self::Failed(url, error) => (
                "Couldn’t add this list".into(),
                format!(
                    "{}.\n{url}",
                    error.map_or_else(
                        || "Mellow Next couldn’t open the lists on this device".into(),
                        reason
                    )
                ),
            ),
        }
    }
    pub fn items(&self) -> Vec<Entry> {
        let mut v = vec![];
        if let Self::Failed(url, error) = self {
            v.push(Entry::new(
                "pencil",
                "Enter another address",
                Op::Sheet(Sheet::AddList),
            ));
            if matches!(error, Some(FetchError::Offline | FetchError::Refused)) {
                v.push(Entry::new(
                    "refresh-cw",
                    "Try again",
                    Op::Filter(Action::Review(url.clone())),
                ));
            }
        }
        v.push(Entry::new("x", "Cancel", Op::Disabled).hint("Esc"));
        v
    }
}

impl From<mellow_filters::Preview> for Offer {
    fn from(preview: mellow_filters::Preview) -> Self {
        let found = &preview.summary;
        let total = found.network + found.cosmetic + found.scriptlets;
        let mut lines = vec![
            format!("{} · {}", rules(total), size(preview.bytes)),
            format!(
                "{} network · {} cosmetic · {} scriptlet",
                count(found.network),
                count(found.cosmetic),
                count(found.scriptlets)
            ),
        ];
        if found.needs_trust > 0 {
            lines.push(format!(
                "{} work only if you trust this list",
                rules(found.needs_trust)
            ));
        }
        if found.unsupported > 0 {
            lines.push(format!(
                "{} {} supported",
                rules(found.unsupported),
                if found.unsupported == 1 {
                    "isn’t"
                } else {
                    "aren’t"
                }
            ));
        }
        lines.push(preview.url.clone());
        Self {
            title: if preview.title.trim().is_empty() {
                mellow_address::page(&preview.url).map_or_else(String::new, |page| page.host)
            } else {
                preview.title
            },
            url: preview.url,
            detail: lines.join("\n"),
        }
    }
}

impl Offer {
    pub fn header(&self) -> (String, String) {
        (
            self.title.clone(),
            format!(
                "{}\n\nA trusted list can change cookies and stored data on the sites you visit. Choose Trusted only if you know who makes this list.",
                self.detail
            ),
        )
    }
    pub fn items(self: &Arc<Self>, trusted: bool) -> Vec<Entry> {
        let choose = |trusted| Op::Menu(Panel::NewList(self.clone(), trusted));
        vec![
            Entry::new("circle", "Standard", choose(false)).radio(!trusted),
            Entry::new("circle", "Trusted", choose(true)).radio(trusted),
            Entry::new(
                "plus",
                if trusted {
                    "Add as a trusted list"
                } else {
                    "Add list"
                },
                Op::Filter(Action::Add(self.clone(), trusted)),
            )
            .gap(),
            Entry::new("x", "Cancel", Op::Disabled).hint("Esc"),
        ]
    }
}

#[cfg(test)]
mod words {
    use super::{Checking, FetchError, age, count, rules, size};

    #[test]
    fn a_list_with_a_bad_directive_names_the_line_and_is_not_added() {
        let error = Some(FetchError::Directive { line: 214 });
        let failed = Checking::Failed("https://lists.test/a.txt".into(), error);
        let (title, detail) = failed.header();
        assert_eq!(title, "Couldn’t add this list");
        assert!(detail.starts_with("Line 214 of this list has a condition or include"));
        assert!(
            failed
                .items()
                .iter()
                .all(|entry| entry.label != "Try again")
        );
    }

    #[test]
    fn counts_sizes_and_ages_read_like_text() {
        assert_eq!([count(0), count(999), count(1000)], ["0", "999", "1,000"]);
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!([rules(1), rules(2)], ["1 rule", "2 rules"]);
        assert_eq!([size(10), size(3 << 20)], ["1 KB", "3.0 MB"]);
        let hour = 3600;
        for (ago, text) in [
            (-5, "just now"),
            (30 * 60, "30 minutes ago"),
            (hour, "1 hour ago"),
            (5 * hour, "5 hours ago"),
            (30 * hour, "yesterday"),
            (72 * hour, "3 days ago"),
        ] {
            assert_eq!(age(1_000_000, 1_000_000 + ago), text);
        }
    }
}
