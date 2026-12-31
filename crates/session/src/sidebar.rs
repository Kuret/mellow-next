pub(crate) mod patch;
use crate::LabError;
use mellow_model::{Axis, Command, Engine, HOME, Id, Item, Model, Pane, Parent, Placement, Target};
use mellow_sync::{Connection, Snapshot};
use std::collections::BTreeMap;

#[derive(Clone, Default, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub folder: bool,
    pub depth: u32,
    pub requested: String,
    pub tab_engine: String,
    pub split: bool,
    pub grid_id: String,
    pub pane_index: u32,
    pub navigation_id: String,
    pub recovered: bool,
    pub url: String,
    pub host: String,
    pub parent_id: String,
    pub renamed: bool,
    pub vertical: bool,
    pub first_percent: u8,
    pub position_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SpaceInfo {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Sidebar {
    pub rows: Vec<Row>,
    pub essentials: Vec<Row>,
    pub spaces: Vec<SpaceInfo>,
    pub space_id: String,
    pub space_name: String,
    pub global_engine: String,
    pub space_engine: String,
    pub connected: bool,
    pub status: String,
    pub paired: bool,
    pub locked: bool,
    pub pending: u64,
    pub conflicts: u64,
    pub sequence: u64,
    pub trace: String,
    pub cursor: String,
}

pub fn name(engine: Option<Engine>) -> String {
    match engine {
        Some(Engine::Gecko) => "Gecko",
        Some(Engine::Chromium) => "Chromium",
        Some(Engine::WebKit) => "WebKit",
        None => "Inherit",
    }
    .into()
}

fn flatten(
    model: &Model,
    space: Id,
    global: Option<Engine>,
    mut changes: Option<&mut patch::Changes>,
) -> (Vec<Row>, Vec<Row>) {
    let mut result = Vec::new();
    let defaults = &model.spaces[&space];
    let mut positions = BTreeMap::new();
    for (&id, grid) in &model.grids {
        if grid.space != space {
            continue;
        }
        let Pane::Split {
            axis,
            first_percent,
            ..
        } = grid.tree
        else {
            continue;
        };
        let mut index = 0;
        grid.tree.visit(&mut |tab| {
            positions.insert(tab, (id, index, axis, first_percent));
            index += 1;
        });
    }
    let mut stack = vec![];
    for (parent, recovered) in [
        (Parent::Recovered(space), true),
        (Parent::Root(space), false),
        (Parent::Essentials, false),
    ] {
        stack.extend(
            model
                .children(parent)
                .iter()
                .rev()
                .map(|&id| (id, 0, recovered)),
        );
    }
    while let Some((id, depth, recovered)) = stack.pop() {
        let node = &model.nodes[&id];
        let folder = matches!(node.item, Item::Folder(_));
        let tab = node.tab();
        let position = positions.get(&id).copied();
        let requested = node.requested_in(defaults, global);
        if let Item::Folder(children) = &node.item {
            stack.extend(
                children
                    .iter()
                    .rev()
                    .map(|&child| (child, depth + 1, recovered)),
            );
        }
        if node.parent.value != Parent::Essentials
            && let Some(changes) = changes.as_deref_mut()
            && changes.kept(
                id,
                node,
                patch::Appearance {
                    depth,
                    recovered,
                    requested,
                    position,
                },
            )
        {
            continue;
        }
        let url = tab.map(|t| t.url.value.as_str()).unwrap_or_default();
        let host = mellow_address::page(url)
            .map(|p| p.host)
            .unwrap_or_default();
        result.push(Row {
            id: id.to_string(),
            title: node.label().into(),
            folder,
            depth,
            requested: name(requested),
            tab_engine: name(tab.and_then(|t| t.engine.value)),
            split: position.is_some(),
            grid_id: position.map(|p| p.0.to_string()).unwrap_or_default(),
            pane_index: position.map_or(0, |p| p.1),
            navigation_id: tab.map(|t| t.url.revision.to_string()).unwrap_or_default(),
            recovered,
            url: url.into(),
            host,
            parent_id: match node.parent.value {
                Parent::Folder(id) => id.to_string(),
                _ => String::new(),
            },
            renamed: tab.is_some_and(|t| t.renamed),
            vertical: position.is_some_and(|p| p.2 == Axis::Vertical),
            first_percent: position.map_or(50, |p| p.3),
            position_id: node.parent.revision.to_string(),
        });
    }
    let rows = result.split_off(model.essentials.len());
    (result, rows)
}

pub fn sidebar(s: &Snapshot, paired: bool, selected: Id) -> Sidebar {
    with_default(
        s,
        paired,
        selected,
        s.model.as_ref().and_then(|m| m.global.value),
    )
}

pub fn with_default(s: &Snapshot, paired: bool, selected: Id, global: Option<Engine>) -> Sidebar {
    project(s, paired, selected, global, None)
}

fn project(
    s: &Snapshot,
    paired: bool,
    selected: Id,
    global: Option<Engine>,
    changes: Option<&mut patch::Changes>,
) -> Sidebar {
    let model = s.model.as_deref();
    let space = model
        .filter(|m| m.spaces.contains_key(&selected))
        .map_or(HOME, |_| selected);
    let spaces: Vec<_> = model
        .into_iter()
        .flat_map(|m| {
            std::iter::once(&HOME)
                .chain(&m.space_order)
                .map(|id| (id, &m.spaces[id]))
        })
        .map(|(id, s)| SpaceInfo {
            id: id.to_string(),
            name: s.name.value.clone(),
            engine: name(s.engine.value),
            empty: s.roots.is_empty() && s.recovered.is_empty(),
        })
        .collect();
    let (essentials, rows) = model
        .map(|m| flatten(m, space, global, changes))
        .unwrap_or_default();
    let status = if !paired {
        "Local only"
    } else {
        match s.connection {
            Connection::Connected if s.pending > 0 => "Syncing",
            Connection::Connected => "Live",
            Connection::Offline => "Offline",
            Connection::Retrying => "Reconnecting",
            Connection::Connecting => "Connecting",
            Connection::Paused(mellow_wire::Stop::Access) => "Access revoked",
            Connection::Paused(mellow_wire::Stop::Rollback) => "Server rollback",
            Connection::Paused(_) => "Sync paused",
        }
    };
    Sidebar {
        rows,
        essentials,
        spaces,
        space_id: space.to_string(),
        space_name: model
            .map(|m| m.spaces[&space].name.value.clone())
            .unwrap_or_default(),
        global_engine: name(model.and(global)),
        space_engine: name(model.and_then(|m| m.spaces[&space].engine.value)),
        connected: s.connection == Connection::Connected,
        status: status.into(),
        paired,
        locked: model.is_none(),
        pending: if paired { s.pending as u64 } else { 0 },
        conflicts: s.conflicts as u64,
        sequence: s.applied,
        cursor: String::new(),
        trace: if model.is_some() {
            s.last_edit
                .map(|id| id.simple().to_string()[..6].to_uppercase())
                .unwrap_or_default()
        } else {
            String::new()
        },
    }
}

#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum Action {
    NewTab,
    NewFolder,
    Rename,
    Close,
    MoveUp,
    MoveDown,
    Nest,
    Outdent,
    Split,
    TabEngine,
    SpaceEngine,
    GlobalEngine,
    Navigate,
    Swap,
}

fn next(current: Option<Engine>) -> Option<Engine> {
    match current {
        None => Some(Engine::Chromium),
        Some(Engine::Chromium) => Some(Engine::Gecko),
        Some(Engine::Gecko) => Some(Engine::WebKit),
        Some(Engine::WebKit) => None,
    }
}

pub fn build(
    m: &Model,
    action: Action,
    selected: &str,
    value: String,
) -> Result<(Id, Command), LabError> {
    let space = selected
        .parse()
        .ok()
        .and_then(|id| {
            if m.spaces.contains_key(&id) {
                Some(id)
            } else {
                m.space_of(id)
            }
        })
        .unwrap_or(HOME);
    let at = Placement::end(space);
    let id = Id::new_v4();
    match action {
        Action::NewTab => {
            return Ok((
                id,
                Command::Open {
                    id,
                    at,
                    title: if value.is_empty() {
                        format!("Test tab {}", m.nodes.len() + 1)
                    } else {
                        value
                    },
                    url: "https://probe.invalid/".into(),
                },
            ));
        }
        Action::NewFolder => {
            return Ok((
                id,
                Command::Folder {
                    id,
                    at,
                    title: if value.trim().is_empty() {
                        format!("Folder {}", m.nodes.len() + 1)
                    } else {
                        value.trim().into()
                    },
                },
            ));
        }
        Action::GlobalEngine | Action::SpaceEngine => {
            let (target, field) = if matches!(action, Action::GlobalEngine) {
                (Target::Global, &m.global)
            } else {
                (Target::Space(space), &m.spaces[&space].engine)
            };
            return Ok((
                HOME,
                Command::Engine {
                    target,
                    prior: field.revision,
                    requested: match value.as_str() {
                        "" => next(field.value),
                        "Gecko" => Some(Engine::Gecko),
                        "Chromium" => Some(Engine::Chromium),
                        "WebKit" => Some(Engine::WebKit),
                        "Inherit" => None,
                        _ => return Err(LabError::Tab),
                    },
                },
            ));
        }
        _ => {}
    }
    let id: Id = selected.parse().map_err(|_| LabError::Select)?;
    let node = m.nodes.get(&id).ok_or(LabError::Select)?;
    let tab = || m.tab(id).ok_or(LabError::Tab);
    let cmd = match action {
        Action::Rename => {
            let title = value.trim().to_owned();
            if title.is_empty() {
                return Err(LabError::Name);
            }
            if title.len() > 1024 {
                return Err(LabError::NameTooLong);
            }
            Command::Rename {
                id,
                prior: node.title.revision,
                title,
            }
        }
        Action::Close => Command::close(id),
        Action::TabEngine => {
            let field = &tab()?.engine;
            Command::Engine {
                target: Target::Tab(id),
                prior: field.revision,
                requested: match value.as_str() {
                    "Gecko" => Some(Engine::Gecko),
                    "Chromium" => Some(Engine::Chromium),
                    "WebKit" => Some(Engine::WebKit),
                    "Inherit" => None,
                    "" => next(field.value),
                    _ => return Err(LabError::Tab),
                },
            }
        }
        Action::Navigate => {
            let url = &tab()?.url;
            Command::Navigate {
                id,
                prior: url.revision,
                url: format!("https://probe.invalid/{}", Id::new_v4()),
            }
        }
        Action::Swap => {
            tab()?;
            let (grid, old) = m
                .grids
                .iter()
                .find(|(_, grid)| grid.tree.contains(id))
                .ok_or(LabError::Pair)?;
            let tree = swap_next(&old.tree, id)?;
            Command::Grid {
                id: *grid,
                space: old.space,
                prior: Some(old.revision),
                tree: Some(tree),
            }
        }
        Action::Split => {
            tab()?;
            if let Some((grid, old)) = m.grids.iter().find(|(_, g)| g.tree.contains(id)) {
                Command::Grid {
                    id: *grid,
                    space,
                    prior: Some(old.revision),
                    tree: None,
                }
            } else {
                let other = flatten(m, space, m.global.value, None)
                    .1
                    .into_iter()
                    .filter(|row| !row.folder && !row.split)
                    .filter_map(|row| row.id.parse().ok())
                    .find(|other: &Id| *other != id)
                    .ok_or(LabError::Pair)?;
                let leaf = |tab| {
                    Box::new(Pane::Tab {
                        pane: Id::new_v4(),
                        tab,
                    })
                };
                Command::Grid {
                    id: Id::new_v4(),
                    space,
                    prior: None,
                    tree: Some(Pane::Split {
                        divider: Id::new_v4(),
                        axis: Axis::Horizontal,
                        first_percent: 50,
                        first: leaf(id),
                        second: leaf(other),
                    }),
                }
            }
        }
        Action::MoveUp | Action::MoveDown | Action::Nest | Action::Outdent => {
            let parent = node.parent.value;
            let siblings = m.children(parent);
            let index = siblings
                .iter()
                .position(|v| *v == id)
                .ok_or(LabError::Select)?;
            let mut to = Placement { parent, ..at };
            match action {
                Action::MoveUp => {
                    to.before = Some(siblings[index.checked_sub(1).ok_or(LabError::Edge)?])
                }
                Action::MoveDown => {
                    to.after = Some(*siblings.get(index + 1).ok_or(LabError::Edge)?)
                }
                Action::Nest => {
                    let folder = siblings[..index]
                        .iter()
                        .rev()
                        .find(|f| matches!(m.nodes[f].item, Item::Folder(_)))
                        .ok_or(LabError::Folder)?;
                    to.parent = Parent::Folder(*folder);
                }
                Action::Outdent => match parent {
                    Parent::Folder(folder) => {
                        to.parent = m.nodes[&folder].parent.value;
                        to.after = Some(folder);
                    }
                    Parent::Recovered(_) => to.parent = Parent::Root(space),
                    Parent::Essentials | Parent::Root(_) => return Err(LabError::Edge),
                },
                _ => unreachable!(),
            }
            Command::Move {
                id,
                prior: node.parent.revision,
                at: to,
            }
        }
        _ => unreachable!(),
    };
    Ok((id, cmd))
}

/// Use the next tab in sidebar pane order, wrapping at the end.
pub(super) fn swap_next(tree: &Pane, tab: Id) -> Result<Pane, LabError> {
    let mut order = Vec::new();
    tree.visit(&mut |item| order.push(item));
    let index = order
        .iter()
        .position(|id| *id == tab)
        .ok_or(LabError::Pair)?;
    let other = order[(index + 1) % order.len()];
    let mut next = tree.clone();
    swap_tabs(&mut next, tab, other);
    Ok(next)
}

// Preserve each pane's identity, orientation and proportions. Only the two
// referenced tabs change, and the complete grid has a single prior revision.
fn swap_tabs(tree: &mut Pane, a: Id, b: Id) {
    match tree {
        Pane::Tab { tab, .. } if *tab == a => *tab = b,
        Pane::Tab { tab, .. } if *tab == b => *tab = a,
        Pane::Tab { .. } => {}
        Pane::Split { first, second, .. } => {
            swap_tabs(first, a, b);
            swap_tabs(second, a, b);
        }
    }
}
