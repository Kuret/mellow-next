mod isolated;
mod open_tabs;
mod review;
use super::{
    Error, Files, id,
    raw::{self, context, parse, set},
    tree,
};
pub use isolated::{Selection, isolated};
use mellow_address::{page, unsafe_text};
use mellow_model::{Command, HOME, Id, Item, Model, Parent, Placement};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenTabs {
    pub collected_ms: Option<u64>,
    pub tabs: u32,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub open_tabs: Option<OpenTabs>,
    pub collected_ms: Option<u64>,
    pub spaces: u32,
    pub folders: u32,
    pub tabs: u32,
    pub essentials: u32,
    pub splits: u32,
    pub only_pins: bool,
    pub existing: u32,
    pub protected_spaces: u32,
    pub protected_tabs: u32,
    pub skipped_spaces: u32,
    pub skipped_folders: u32,
    pub skipped_tabs: u32,
    pub skipped_splits: u32,
    pub placeholders: u32,
}

#[derive(Debug, Clone)]
pub struct PinChoice {
    pub tab: Id,
    pub essential: bool,
    pub pinned_url: String,
    pub current_url: String,
    current_title: String,
}

pub struct Plan {
    summary: Summary,
    changes: Vec<PinChoice>,
    commands: Vec<Command>,
}

impl Plan {
    pub fn summary(&self) -> &Summary {
        &self.summary
    }
    pub fn differences(&self) -> &[PinChoice] {
        &self.changes
    }
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
    pub fn first_space(&self) -> Option<Id> {
        self.commands.iter().find_map(|cmd| match cmd {
            Command::CreateSpace { id, .. } => Some(*id),
            Command::Folder { at, .. } | Command::Reopen { at, .. } => Some(at.space),
            _ => None,
        })
    }

    /// The caller can change only which of two reviewed URLs to use. It
    /// cannot supply new content in place of the confirmed snapshot.
    pub fn into_commands(mut self, current: &BTreeSet<Id>) -> Vec<Command> {
        let changes: BTreeMap<_, _> = self
            .changes
            .into_iter()
            .filter(|pin| current.contains(&pin.tab))
            .map(|pin| (pin.tab, pin))
            .collect();
        for cmd in &mut self.commands {
            if let Command::Reopen {
                id,
                url,
                title,
                renamed,
                ..
            } = cmd
                && let Some(pin) = changes.get(id)
            {
                url.clone_from(&pin.current_url);
                if !*renamed {
                    title.clone_from(&pin.current_title);
                }
            }
        }
        self.commands
    }
}

fn label(raw: Option<&str>, fallback: &str, max: usize) -> String {
    let source = raw.unwrap_or_default().trim();
    let mut name = String::new();
    for ch in source.chars().filter(|ch| !unsafe_text(*ch)) {
        if name.len() + ch.len_utf8() > max {
            break;
        }
        name.push(ch);
    }
    if name.trim().is_empty() {
        fallback.to_owned()
    } else {
        name
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 256 && key.trim() == key && !key.chars().any(unsafe_text)
}

fn duplicates<'a>(keys: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    keys.filter(|key| !seen.insert(*key))
        .map(str::to_owned)
        .collect()
}

fn exists(model: &Model, id: Id) -> bool {
    model.nodes.contains_key(&id)
        || model.spaces.contains_key(&id)
        || model.grids.contains_key(&id)
        || model.closed.contains(&id)
}

struct Link {
    url: String,
    title: String,
}
fn link(data: &RawValue) -> Option<Link> {
    let entry: raw::Entry<'_> = parse(data)?;
    if entry.post.is_some() {
        return None;
    }
    let dest = page(&entry.url)?;
    Some(Link {
        url: dest.url,
        title: label(entry.title.as_deref(), &dest.host, 1024),
    })
}

fn current(tab: &raw::Tab<'_>) -> Option<Link> {
    let entries: raw::List<'_, 10000> = parse(tab.entries?)?;
    let entries = entries.0;
    let at = tab
        .index
        .filter(|&index| index > 0)
        .unwrap_or(entries.len())
        .min(entries.len());
    link(entries.get(at.checked_sub(1)?)?)
}

struct Directory<'a> {
    namespace: Id,
    model: &'a Model,
    spaces: BTreeMap<String, Id>,
    protected: BTreeSet<String>,
    // Isolated destinations have just one Space. Keep the source workspaces
    // as top-level folders within it, including on repeat imports.
    headings: BTreeMap<String, (Id, String)>,
    folders: BTreeMap<String, raw::Folder>,
    folder_order: Vec<String>,
    splits: BTreeSet<String>,
}

impl<'m> Directory<'m> {
    fn new(namespace: Id, model: &'m Model) -> Self {
        Self {
            namespace,
            model,
            spaces: BTreeMap::new(),
            protected: BTreeSet::new(),
            headings: BTreeMap::new(),
            folders: BTreeMap::new(),
            folder_order: vec![],
            splits: BTreeSet::new(),
        }
    }
    fn spaces(&mut self, spaces: Vec<raw::Space>, plan: &mut Plan) {
        let ambiguous = duplicates(spaces.iter().map(|space| space.uuid.as_str()));
        for space in spaces {
            let key = space.uuid;
            if set(&space.locked) || context(space.container_tab_id) != 0 || set(&space.is_private)
            {
                self.protected.insert(key);
                plan.summary.protected_spaces += 1;
                continue;
            }
            if ambiguous.contains(&key) {
                plan.summary.skipped_spaces += 1;
                continue;
            }
            let id = id(self.namespace, "space", &key);
            if exists(self.model, id) {
                plan.summary.existing += 1;
                if !self.model.spaces.contains_key(&id) {
                    continue;
                }
            } else {
                plan.commands.push(Command::CreateSpace {
                    id,
                    name: label(space.name.as_deref(), "Imported Space", 128),
                });
                plan.summary.spaces += 1;
            }
            self.spaces.insert(key, id);
        }
    }

    fn folders(&mut self, data: Vec<&RawValue>, stats: &mut Summary) {
        let mut rows = vec![];
        for item in data {
            if let Some(row) = parse::<raw::Folder>(item)
                && valid_key(&row.id)
            {
                rows.push(row);
            } else {
                stats.skipped_folders += 1;
            }
        }
        let ambiguous = duplicates(rows.iter().map(|r| r.id.as_str()));
        for row in rows {
            if ambiguous.contains(&row.id) {
                stats.skipped_folders += 1;
                continue;
            }
            if !set(&row.split_view_group) {
                self.folder_order.push(row.id.clone());
            }
            self.folders.insert(row.id.clone(), row);
        }
    }

    /// Resolve every ancestor before emitting anything. A corrupt link, a
    /// moved parent or an unsupported privacy boundary cannot redirect children.
    fn chain<'a>(
        &'a self,
        space: &str,
        mut group: &'a str,
        container: u32,
    ) -> Option<Vec<&'a raw::Folder>> {
        let mut path = vec![];
        let mut seen = BTreeSet::new();
        while !group.is_empty() {
            if seen.len() >= 32 || !seen.insert(group.to_owned()) {
                return None;
            }
            let Some(folder) = self.folders.get(group) else {
                if seen.len() == 1 && self.splits.contains(group) {
                    break;
                }
                return None;
            };
            let split = set(&folder.split_view_group);
            if set(&folder.is_live_folder)
                || set(&folder.locked)
                || set(&folder.is_private)
                || !matches!(context(folder.user_context_id), c if c == 0 || c == container)
            {
                return None;
            }
            let owner = folder.workspace_id.as_deref().unwrap_or("");
            if (owner != space && !(split && owner.is_empty())) || (split && seen.len() != 1) {
                return None;
            }
            if !split {
                path.push(folder);
            }
            group = folder.parent_id.as_deref().unwrap_or("");
        }
        path.reverse();
        Some(path)
    }

    // Empty folders can lack a tab sentinel. Honor a saved sibling only
    // within the destination parent. Missing anchors fall back to strip order.
    fn apply_anchors(&self, commands: &mut [Command]) {
        let mut hints = BTreeMap::new();
        for folder in self.folders.values() {
            if let Some(previous) = &folder.prev_sibling_info {
                hints.insert(id(self.namespace, "folder", &folder.id), previous);
            }
        }
        let mut first = BTreeMap::new();
        for cmd in commands {
            let (item, at) = match cmd {
                Command::Reopen { id, at, .. } | Command::Folder { id, at, .. } => (*id, at),
                _ => continue,
            };
            let parent = match at.parent {
                Parent::Root(id) | Parent::Folder(id) => id,
                _ => continue,
            };
            if let Some(hint) = hints.get(&item) {
                let key = hint.id.as_deref().filter(|s| valid_key(s));
                match (hint.kind.as_str(), key) {
                    ("tab", Some(key)) => at.after = Some(id(self.namespace, "tab", key)),
                    ("group", Some(key)) => at.after = Some(id(self.namespace, "folder", key)),
                    ("start", _) => {
                        at.before = first.insert(parent, item);
                    }
                    _ => {}
                }
            }
            first.entry(parent).or_insert(item);
        }
    }

    fn placement(
        &self,
        space: &str,
        group: &str,
        container: u32,
        placed: &mut BTreeSet<Id>,
        plan: &mut Plan,
    ) -> Option<Placement> {
        let target = *self.spaces.get(space)?;
        let mut at = Placement::end(target);
        let chain = self.chain(space, group, container)?;
        let heading = self
            .headings
            .get(space)
            .map(|(id, name)| (*id, Some(name.as_str())));
        let nested = chain
            .into_iter()
            .map(|f| (id(self.namespace, "folder", &f.id), f.name.as_deref()));
        for (fid, title) in heading.into_iter().chain(nested) {
            if exists(self.model, fid) {
                if self.model.space_of(fid) != Some(target)
                    || !self.model.nodes.get(&fid).is_some_and(|node| {
                        matches!(node.item, Item::Folder(_)) && node.parent.value == at.parent
                    })
                {
                    return None;
                }
                if placed.insert(fid) {
                    plan.summary.existing += 1;
                }
            } else if placed.insert(fid) {
                plan.commands.push(Command::Folder {
                    id: fid,
                    title: label(title, "Imported folder", 1024),
                    at,
                });
                plan.summary.folders += 1;
            }
            at.parent = Parent::Folder(fid);
        }
        Some(at)
    }
}

struct Member {
    tab: Id,
    destination: Id,
    workspace: Id,
}

type Groups = BTreeMap<String, BTreeMap<String, Member>>;

struct Board {
    container: u32,
    plan: Plan,
    placed: BTreeSet<Id>,
    groups: Groups,
}

impl Board {
    fn new(summary: Summary) -> Self {
        Self {
            container: 0,
            plan: Plan {
                summary,
                commands: vec![],
                changes: vec![],
            },
            placed: BTreeSet::new(),
            groups: Groups::new(),
        }
    }

    fn tab(&mut self, row: raw::Tab<'_>, ambiguous: &BTreeSet<String>, dir: &Directory<'_>) {
        let Self {
            container,
            plan,
            placed,
            groups,
        } = self;
        let space = row.zen_workspace.as_deref().unwrap_or_default();
        let group = row.group_id.as_deref().unwrap_or_default();
        let essential = set(&row.zen_essential);
        let pinned = essential || set(&row.pinned);
        let accepts = |id: Option<raw::Container>| id.is_none_or(|v| v.0 == *container);
        if !accepts(row.user_context_id)
            || set(&row.is_private)
            || dir.protected.contains(space)
            || pinned
                && row
                    .pin
                    .as_ref()
                    .is_some_and(|p| !accepts(p.user_context_id))
        {
            plan.summary.protected_tabs += 1;
            return;
        }
        if set(&row.zen_is_empty) {
            // Empty group sentinels reserve a folder's position in strip order.
            if !group.is_empty() {
                let owner = if space.is_empty() {
                    dir.folders
                        .get(group)
                        .and_then(|f| f.workspace_id.as_deref())
                        .unwrap_or_default()
                } else {
                    space
                };
                dir.placement(owner, group, *container, placed, plan);
            }
            plan.summary.placeholders += 1;
            return;
        }
        let key = row.zen_sync_id.as_deref().unwrap_or_default();
        if !valid_key(key)
            || ambiguous.contains(key)
            || set(&row.zen_is_glance)
            || set(&row.zen_live_folder_item_id)
        {
            plan.summary.skipped_tabs += 1;
            return;
        }
        let tab = id(dir.namespace, "tab", key);
        if exists(dir.model, tab) {
            plan.summary.existing += 1;
            return;
        }
        let current = current(&row);
        let original = if pinned {
            row.pin.as_ref().and_then(|pin| link(pin.entry?))
        } else {
            None
        };
        let (main, alternative) = match (original, current) {
            (Some(a), Some(b)) if a.url != b.url => (a, Some(b)),
            (Some(one), _) | (None, Some(one)) => (one, None),
            _ => {
                plan.summary.skipped_tabs += 1;
                return;
            }
        };
        let at = if essential {
            if !group.is_empty() || (!space.is_empty() && !dir.spaces.contains_key(space)) {
                plan.summary.skipped_tabs += 1;
                return;
            }
            plan.summary.essentials += 1;
            Placement {
                parent: Parent::Essentials,
                ..Placement::end(HOME)
            }
        } else {
            let Some(at) = dir.placement(space, group, *container, placed, plan) else {
                plan.summary.skipped_tabs += 1;
                return;
            };
            plan.summary.tabs += 1;
            if row.from_session
                && let Some(open) = &mut plan.summary.open_tabs
            {
                open.tabs += 1;
            }
            if !pinned {
                plan.summary.only_pins = false;
            }
            if dir.splits.contains(group) {
                groups.entry(group.to_owned()).or_default().insert(
                    key.to_owned(),
                    Member {
                        tab,
                        destination: at.space,
                        workspace: dir.headings.get(space).map_or(at.space, |(id, _)| *id),
                    },
                );
            }
            at
        };
        if let Some(other) = alternative {
            plan.changes.push(PinChoice {
                tab,
                essential,
                pinned_url: main.url.clone(),
                current_url: other.url,
                current_title: other.title,
            });
        }
        let custom = label(row.zen_static_label.as_deref(), "", 1024);
        let renamed = !custom.is_empty();
        plan.commands.push(Command::Reopen {
            id: tab,
            at,
            title: if renamed { custom } else { main.title },
            url: main.url,
            renamed,
            engine: None,
        });
    }

    fn finish(self, dir: &Directory<'_>, splits: &[raw::Split<'_>]) -> Result<Plan, Error> {
        let Self {
            mut plan, groups, ..
        } = self;
        dir.apply_anchors(&mut plan.commands);
        let ambiguous = duplicates(splits.iter().map(|s| s.group_id.as_str()));
        for split in splits {
            if !dir.headings.is_empty() && !groups.contains_key(&split.group_id) {
                continue;
            }
            let grid = id(dir.namespace, "grid", &split.group_id);
            if exists(dir.model, grid) {
                plan.summary.existing += 1;
            } else if !ambiguous.contains(&split.group_id)
                && let Some(cmd) = groups
                    .get(&split.group_id)
                    .and_then(|g| layout(split, grid, g))
            {
                plan.commands.push(cmd);
                plan.summary.splits += 1;
            } else {
                plan.summary.skipped_splits += 1;
            }
        }
        plan.summary.only_pins &= plan.summary.tabs + plan.summary.essentials > 0;
        if plan.commands.len() > 12000 {
            return Err(Error::Limit);
        }
        Ok(plan)
    }
}
fn layout(data: &raw::Split<'_>, grid: Id, members: &BTreeMap<String, Member>) -> Option<Command> {
    let first = members.values().next()?;
    let space = first.destination;
    if members
        .values()
        .any(|m| m.workspace != first.workspace || m.destination != space)
    {
        return None;
    }
    let sources = members
        .iter()
        .map(|(key, member)| (key.clone(), member.tab))
        .collect();
    Some(Command::Grid {
        id: grid,
        space,
        prior: None,
        tree: Some(tree::restore(grid, data, &sources)?),
    })
}

struct Rows<'a> {
    spaces: Vec<raw::Space>,
    tabs: Vec<raw::Tab<'a>>,
    splits: Vec<raw::Split<'a>>,
    ambiguous: BTreeSet<String>,
    summary: Summary,
}

fn index<'a>(files: &'a Files, dir: &mut Directory<'_>) -> Result<Rows<'a>, Error> {
    let (raw, session) = open_tabs::sources(files)?;
    if set(&raw.is_private) || raw.spaces.0.is_empty() {
        return Err(Error::Format);
    }

    let mut summary = Summary {
        collected_ms: raw.last_collected,
        only_pins: true,
        ..Summary::default()
    };
    let mut spaces = vec![];
    for source in raw.spaces.0 {
        if let Some(space) = parse::<raw::Space>(source)
            && valid_key(&space.uuid)
        {
            spaces.push(space);
        } else {
            summary.skipped_spaces += 1;
        }
    }
    if let Some(rows) = raw.folders {
        dir.folders(rows.0, &mut summary);
    }
    let mut splits: Vec<raw::Split<'_>> = vec![];
    if let Some(items) = raw.split_view_data {
        for row in items.0 {
            if let Some(split) = parse::<raw::Split>(row)
                && valid_key(&split.group_id)
            {
                dir.splits.insert(split.group_id.clone());
                splits.push(split);
            } else {
                summary.skipped_splits += 1;
            }
        }
    }
    let mut tabs = Vec::new();
    let mut malformed = BTreeSet::new();
    for row in raw.tabs.0 {
        if let Some(tab) = parse::<raw::Tab>(row) {
            tabs.push(tab);
        } else {
            summary.skipped_tabs += 1;
            if let Some(key) = parse::<raw::TabKey>(row) {
                malformed.insert(key.id);
            }
        }
    }

    let mut ambiguous = duplicates(tabs.iter().filter_map(|tab| tab.zen_sync_id.as_deref()));
    ambiguous.extend(malformed);
    let mut rows = Rows {
        spaces,
        tabs,
        splits,
        ambiguous,
        summary,
    };
    if let Some(session) = session {
        open_tabs::supplement(&mut rows, dir, session)?;
    }
    Ok(rows)
}

/// Prepare additions against an immutable snapshot. The caller must recheck
/// the plan before commit. No profile is opened or modified by this crate.
pub fn prepare(files: impl Into<Files>, namespace: Id, model: &Model) -> Result<Plan, Error> {
    let files = files.into().unpack()?;

    let mut dir = Directory::new(namespace, model);
    let rows = index(&files, &mut dir)?;
    let mut board = Board::new(rows.summary);
    dir.spaces(rows.spaces, &mut board.plan);
    for tab in rows.tabs {
        board.tab(tab, &rows.ambiguous, &dir);
    }
    for folder_id in &dir.folder_order {
        let space = dir.folders[folder_id]
            .workspace_id
            .as_deref()
            .unwrap_or_default();
        if dir
            .placement(
                space,
                folder_id,
                board.container,
                &mut board.placed,
                &mut board.plan,
            )
            .is_none()
        {
            board.plan.summary.skipped_folders += 1;
        }
    }

    board.finish(&dir, &rows.splits)
}
