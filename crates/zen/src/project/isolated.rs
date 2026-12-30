//! A user chooses one source in an already open isolated destination.
//! Never expose these plans to the ordinary importer. Discard the original
//! history and the unselected tab data before returning to the UI.
use super::*;

pub struct Selection {
    pub container: Option<u32>,
    // Position among locked Spaces and a bounded display label. No source
    // UUID, site addresses or credentials are needed in the chooser.
    pub locked_space: Option<(u32, String)>,
    // A real tab set to "No Container" inside a container-default Space
    // stays separate from both ordinary tabs and that default container.
    pub uncontained_space: Option<(u32, String)>,
    pub plan: Plan,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    #[default]
    Container,
    NoContainer(usize),
    Locked(usize),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Source {
    scope: Scope,
    container: u32,
}

impl Source {
    fn separate(self) -> bool {
        self.container != 0 || self.scope != Scope::Container
    }
}

struct Catalog {
    spaces: BTreeMap<String, (usize, Source)>,
    locked: Vec<String>,
    boards: BTreeMap<Source, Board>,
    collected: Option<u64>,
    open_tabs: Option<OpenTabs>,
    commands: usize,
}

impl Catalog {
    fn new(rows: &Rows<'_>, dir: &mut Directory<'_>, protected: bool) -> Self {
        let mut spaces = BTreeMap::new();
        let mut locked = vec![];
        let ambiguous = duplicates(rows.spaces.iter().map(|s| s.uuid.as_str()));
        for (index, space) in rows.spaces.iter().enumerate() {
            if set(&space.is_private)
                || ambiguous.contains(&space.uuid)
                || (set(&space.locked) && !protected)
            {
                continue;
            }
            let title = label(space.name.as_deref(), "Imported Space", 128);
            let source = Source {
                container: context(space.container_tab_id),
                scope: if set(&space.locked) {
                    locked.push(title.clone());
                    Scope::Locked(locked.len() - 1)
                } else {
                    Scope::Container
                },
            };
            spaces.insert(space.uuid.clone(), (index, source));
            dir.spaces.insert(space.uuid.clone(), HOME);
            dir.headings.insert(
                space.uuid.clone(),
                (id(dir.namespace, "workspace-folder", &space.uuid), title),
            );
        }
        Self {
            spaces,
            locked,
            boards: BTreeMap::new(),
            collected: rows.summary.collected_ms,
            open_tabs: rows.summary.open_tabs,
            commands: 0,
        }
    }

    fn source(&self, tab: &raw::Tab<'_>, dir: &Directory<'_>) -> Option<Source> {
        if set(&tab.is_private) || set(&tab.zen_is_glance) || set(&tab.zen_live_folder_item_id) {
            return None;
        }
        let mut key = tab.zen_workspace.as_deref().unwrap_or_default();
        if key.is_empty() && set(&tab.zen_is_empty) {
            key = dir
                .folders
                .get(tab.group_id.as_ref()?)?
                .workspace_id
                .as_deref()?;
        }
        let (index, mut source) = if key.is_empty() && set(&tab.zen_essential) {
            (0, Source::default())
        } else {
            *self.spaces.get(key)?
        };
        // A tab may override the workspace default. Never merge credentials
        // or addresses from two different contexts in a pin review.
        let pin = if set(&tab.zen_essential) || set(&tab.pinned) {
            tab.pin.as_ref().and_then(|p| p.user_context_id)
        } else {
            None
        };
        if let (Some(a), Some(b)) = (tab.user_context_id, pin)
            && a.0 != b.0
        {
            return None;
        }
        if let Some(value) = tab.user_context_id.or(pin) {
            if value.0 == 0 && source.container != 0 && source.scope == Scope::Container {
                source.scope = Scope::NoContainer(index);
            }
            source.container = value.0;
        }
        source.separate().then_some(source)
    }

    fn add(&mut self, source: Source, f: impl FnOnce(&mut Board)) -> Result<(), Error> {
        // Bound fan-out even when thousands of tabs share deep folder chains.
        if self.boards.len() >= 128 && !self.boards.contains_key(&source) {
            return Err(Error::Limit);
        }
        let board = self.boards.entry(source).or_insert_with(|| {
            let mut board = Board::new(Summary {
                collected_ms: self.collected,
                open_tabs: self.open_tabs,
                only_pins: true,
                ..Summary::default()
            });
            board.container = source.container;
            board
        });
        let prior = board.plan.commands.len();
        f(board);
        self.commands += board.plan.commands.len() - prior;
        if self.commands > 24000 {
            return Err(Error::Limit);
        }
        Ok(())
    }
}

/// Project container tabs and optionally locked workspaces into separate
/// candidate plans. The caller must enforce the destination's access grant
/// before requesting locked entries and again when committing a choice.
pub fn isolated(
    files: impl Into<Files>,
    namespace: Id,
    model: &Model,
    protected: bool,
) -> Result<Vec<Selection>, Error> {
    let files = files.into().unpack()?;
    let mut dir = Directory::new(namespace, model);
    let rows = index(&files, &mut dir)?;
    let mut catalog = Catalog::new(&rows, &mut dir, protected);
    for mut tab in rows.tabs {
        // Zen's empty-folder placeholders have context zero even when the
        // folder belongs to a container. They carry no page of their own.
        if set(&tab.zen_is_empty) && context(tab.user_context_id) == 0 {
            tab.user_context_id = tab
                .group_id
                .as_ref()
                .and_then(|key| dir.folders.get(key))
                .and_then(|folder| folder.user_context_id)
                .filter(|context| context.0 != 0);
        }
        if let Some(source) = catalog.source(&tab, &dir) {
            catalog.add(source, |board| board.tab(tab, &rows.ambiguous, &dir))?;
        }
    }
    // Preserve empty folders only inside their own workspace's default
    // context. A matching tab already brought along its complete ancestry.
    for fid in &dir.folder_order {
        let folder = &dir.folders[fid];
        let key = folder.workspace_id.as_deref().unwrap_or_default();
        let Some((_, mut source)) = catalog.spaces.get(key).copied() else {
            continue;
        };
        if context(folder.user_context_id) != 0 {
            source.container = context(folder.user_context_id);
        }
        if source.separate() && dir.chain(key, fid, source.container).is_some() {
            catalog.add(source, |board| {
                if dir
                    .placement(
                        key,
                        fid,
                        source.container,
                        &mut board.placed,
                        &mut board.plan,
                    )
                    .is_none()
                {
                    board.plan.summary.skipped_folders += 1;
                }
            })?;
        }
    }
    // The tab strip can interleave workspaces. Create the new top-level
    // folders in Space order, before their children, without moving any
    // previously imported item or changing the relative order of siblings.
    let order: BTreeMap<_, _> = rows
        .spaces
        .iter()
        .enumerate()
        .filter_map(|(i, space)| dir.headings.get(&space.uuid).map(|(id, _)| (*id, i)))
        .collect();
    let mut result = vec![];
    for (source, mut board) in catalog.boards {
        board.plan.commands.sort_by_key(|cmd| match cmd {
            Command::Folder { id, .. } => order.get(id).copied().unwrap_or(usize::MAX),
            _ => usize::MAX,
        });
        let plan = board.finish(&dir, &rows.splits)?;
        if plan.is_empty() && plan.summary().existing == 0 && plan.summary().skipped_tabs == 0 {
            continue;
        }
        result.push(Selection {
            container: (source.container != 0).then_some(source.container),
            locked_space: match source.scope {
                Scope::Locked(n) => Some((n as u32 + 1, catalog.locked[n].clone())),
                _ => None,
            },
            uncontained_space: match source.scope {
                Scope::NoContainer(n) => {
                    Some((n as u32 + 1, dir.headings[&rows.spaces[n].uuid].1.clone()))
                }
                _ => None,
            },
            plan,
        });
    }
    Ok(result)
}
