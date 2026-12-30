//! A second, explicitly selected Zen session file may hold ordinary tabs
//! which the sidebar snapshot omitted. The snapshot owns all workspace,
//! folder, pin and Essential decisions. Never take a URL from a closed tab.
use super::*;

pub(super) fn sources(
    files: &Files,
) -> Result<(raw::Sidebar<'_>, Option<raw::SessionFile<'_>>), Error> {
    let primary = serde_json::from_slice::<raw::Sidebar>(&files.first);
    let Some(other) = files.second.as_deref() else {
        return match primary {
            Ok(sidebar) => Ok((sidebar, None)),
            Err(_) if session(&files.first).is_ok() => Err(Error::MissingSidebar),
            Err(_) => Err(Error::Format),
        };
    };
    let (sidebar, extra) = match primary {
        Ok(sidebar) => (sidebar, other),
        Err(_) => (
            serde_json::from_slice(other).map_err(|_| Error::Mismatch)?,
            &*files.first,
        ),
    };
    Ok((sidebar, Some(session(extra)?)))
}

fn session(bytes: &[u8]) -> Result<raw::SessionFile<'_>, Error> {
    let file: raw::SessionFile<'_> = serde_json::from_slice(bytes).map_err(|_| Error::Mismatch)?;
    if set(&file.is_private) || file.spaces.is_some() || file.windows.0.is_empty() {
        return Err(Error::Mismatch);
    }
    Ok(file)
}

#[derive(PartialEq, Eq)]
struct Policy {
    locked: bool,
    container: u32,
}

fn policy(space: &raw::Space) -> Option<Policy> {
    (!set(&space.is_private) && valid_key(&space.uuid)).then(|| Policy {
        locked: set(&space.locked),
        container: context(space.container_tab_id),
    })
}

fn shared_spaces(spaces: raw::List<'_, 512>, primary: &BTreeMap<&str, Policy>) -> BTreeSet<String> {
    let spaces: Vec<raw::Space> = spaces.0.into_iter().filter_map(parse).collect();
    let ambiguous = duplicates(spaces.iter().map(|s| s.uuid.as_str()));
    spaces
        .into_iter()
        .filter_map(|s| {
            let expected = primary.get(s.uuid.as_str())?;
            (expected == &policy(&s)? && !ambiguous.contains(&s.uuid)).then_some(s.uuid)
        })
        .collect()
}

// Zen can save a stand-in for a tab that is live in another window.
// Prefer a nonblank copy, then the active mirror, retaining the strip
// position at which we first saw that tab.
fn blank(tab: &raw::Tab<'_>) -> bool {
    let Some(entries) = tab.entries else {
        return true;
    };
    let Some(items) = parse::<raw::List<'_, 1>>(entries) else {
        return false;
    };
    match items.0.as_slice() {
        [] => true,
        [entry] => parse::<raw::Entry<'_>>(entry).is_some_and(|e| {
            matches!(
                e.url.as_str(),
                "about:blank" | "about:newtab" | "about:home" | "about:privatebrowsing"
            )
        }),
        _ => false,
    }
}

// Bound the work even when a session contains many copies of one tab.
const MAX_MIRRORS: usize = 80_000;
const MAX_TABS: usize = 10_000;

struct Mirror<'a> {
    blank: bool,
    tab: raw::Tab<'a>,
}

impl Mirror<'_> {
    fn same_source(&self, other: &Self) -> bool {
        self.tab.zen_workspace == other.tab.zen_workspace
            && self.tab.user_context_id.map(|c| c.0) == other.tab.user_context_id.map(|c| c.0)
    }

    fn preferred_over(&self, other: &Self) -> bool {
        if self.blank != other.blank {
            return !self.blank;
        }
        set(&self.tab.active)
    }
}

#[derive(Default)]
struct Mirrors<'a> {
    positions: BTreeMap<String, usize>,
    choices: Vec<Option<Mirror<'a>>>,
}

impl<'a> Mirrors<'a> {
    fn collect(
        &mut self,
        data: &'a RawValue,
        shared: &BTreeSet<String>,
        known: &BTreeSet<&str>,
        skipped: &mut u32,
    ) -> Result<(), Error> {
        let tab = parse::<raw::Tab>(data);
        let id = match &tab {
            Some(tab) => tab.zen_sync_id.clone(),
            None => parse::<raw::TabKey>(data).map(|key| key.id),
        };
        let Some(id) = id.filter(|key| valid_key(key)) else {
            *skipped += 1;
            return Ok(());
        };
        if known.contains(id.as_str()) {
            return Ok(());
        }
        let candidate = tab
            .filter(|t| {
                t.zen_workspace.as_ref().is_some_and(|s| shared.contains(s))
                    && !set(&t.pinned)
                    && !set(&t.zen_essential)
                    && !set(&t.is_private)
                    && !set(&t.zen_is_empty)
                    && !set(&t.zen_is_glance)
                    && !set(&t.zen_live_folder_item_id)
            })
            .map(|tab| Mirror {
                blank: blank(&tab),
                tab,
            });
        let index = *self.positions.entry(id).or_insert(self.choices.len());
        let Some(slot) = self.choices.get_mut(index) else {
            if index >= MAX_TABS {
                return Err(Error::Limit);
            }
            self.choices.push(candidate);
            return Ok(());
        };
        // A disagreement about which Space or container owns this ID cannot
        // be resolved by picking the most recently active copy.
        if let (Some(kept), Some(candidate)) = (slot.as_ref(), candidate)
            && kept.same_source(&candidate)
        {
            if candidate.preferred_over(kept) {
                *slot = Some(candidate);
            }
        } else {
            *slot = None;
        }
        Ok(())
    }
}

pub(super) fn supplement<'a>(
    rows: &mut Rows<'a>,
    dir: &mut Directory<'_>,
    session: raw::SessionFile<'a>,
) -> Result<(), Error> {
    let repeated = duplicates(rows.spaces.iter().map(|s| s.uuid.as_str()));
    let primary: BTreeMap<_, _> = rows
        .spaces
        .iter()
        .filter(|s| !repeated.contains(&s.uuid))
        .filter_map(|s| Some((s.uuid.as_str(), policy(s)?)))
        .collect();
    let known: BTreeSet<_> = rows
        .tabs
        .iter()
        .filter_map(|t| t.zen_sync_id.as_deref())
        .chain(rows.ambiguous.iter().map(String::as_str))
        .collect();
    let mut mirrors = Mirrors::default();
    let mut matched = false;
    let mut layouts = vec![];
    let mut total = 0;
    for record in session.windows.0 {
        let Some(window) = parse::<raw::Window>(record) else {
            continue;
        };
        if set(&window.is_private)
            || set(&window.is_popup)
            || set(&window.is_taskbar_tab)
            || set(&window.is_mini_window)
            || set(&window.is_zen_unsynced)
        {
            continue;
        }
        let shared = shared_spaces(window.spaces, &primary);
        if shared.is_empty() {
            continue;
        }
        matched = true;
        total += window.tabs.0.len();
        if total > MAX_MIRRORS {
            return Err(Error::Limit);
        }
        for item in window.tabs.0 {
            mirrors.collect(item, &shared, &known, &mut rows.summary.skipped_tabs)?;
        }
        if let Some(splits) = window.split_view_data {
            layouts.extend(splits.0);
            if layouts.len() > MAX_MIRRORS {
                return Err(Error::Limit);
            }
        }
    }
    if !matched {
        return Err(Error::Mismatch);
    }
    rows.summary.open_tabs = Some(OpenTabs {
        collected_ms: session.session.and_then(|s| s.last_update),
        tabs: 0,
    });
    let mut groups = BTreeSet::new();
    for choice in mirrors.choices {
        let Some(Mirror { mut tab, .. }) = choice else {
            rows.summary.skipped_tabs += 1;
            continue;
        };
        if rows.tabs.len() >= MAX_TABS {
            return Err(Error::Limit);
        }
        if let Some(group) = &tab.group_id
            && valid_key(group)
        {
            groups.insert(group.clone());
        }
        tab.from_session = true;
        rows.tabs.push(tab);
    }
    // Never override a saved folder or layout. The board and tree checks
    // require all members of a split in one source and one destination.
    for row in layouts {
        let Some(split) = parse::<raw::Split>(row) else {
            continue;
        };
        if groups.contains(&split.group_id)
            && !dir
                .folders
                .get(&split.group_id)
                .is_some_and(|f| !set(&f.split_view_group))
            && dir.splits.insert(split.group_id.clone())
        {
            if rows.splits.len() >= 2048 {
                return Err(Error::Limit);
            }
            rows.splits.push(split);
        }
    }
    Ok(())
}
