use crate::LabError;
use mellow_model::{Axis, Command, Engine, HOME, Id, Item, Model, Pane, Parent, Placement, Target};
use mellow_sync::{Connection, Snapshot};
use std::collections::BTreeMap;

#[derive(Clone, Debug, uniffi::Record)]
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
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct Sidebar {
    pub rows: Vec<Row>,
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

fn flatten(model: &Model) -> Vec<Row> {
    let mut result = Vec::new();
    let mut positions = BTreeMap::new();
    for (&id, grid) in &model.grids {
        let mut index = 0;
        grid.tree.visit(&mut |tab| {
            positions.insert(tab, (id, index));
            index += 1;
        });
    }
    let mut stack = vec![];
    for (parent, recovered) in [(Parent::Recovered(HOME), true), (Parent::Root(HOME), false)] {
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
        result.push(Row {
            id: id.to_string(),
            title: node.title.value.clone(),
            folder,
            depth,
            requested: name(model.requested(id)),
            tab_engine: name(model.tab(id).and_then(|t| t.engine.value)),
            split: positions.contains_key(&id),
            grid_id: positions
                .get(&id)
                .map(|p| p.0.to_string())
                .unwrap_or_default(),
            pane_index: positions.get(&id).map_or(0, |p| p.1),
            navigation_id: model
                .tab(id)
                .map(|t| t.url.revision.to_string())
                .unwrap_or_default(),
            recovered,
        });
        if folder {
            stack.extend(
                model
                    .children(Parent::Folder(id))
                    .iter()
                    .rev()
                    .map(|&child| (child, depth + 1, recovered)),
            );
        }
    }
    result
}

pub fn sidebar(s: &Snapshot, paired: bool) -> Sidebar {
    let model = s.model.as_deref();
    let status = if !paired {
        "Local only"
    } else {
        match s.connection {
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
        rows: model.map(flatten).unwrap_or_default(),
        global_engine: name(model.and_then(|m| m.global.value)),
        space_engine: name(model.and_then(|m| m.spaces[&HOME].engine.value)),
        connected: s.connection == Connection::Connected,
        status: status.into(),
        paired,
        locked: model.is_none(),
        pending: if paired { s.pending as u64 } else { 0 },
        conflicts: s.conflicts as u64,
        sequence: s.applied,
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
    let at = Placement::end(HOME);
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
                    title: format!("Folder {}", m.nodes.len() + 1),
                },
            ));
        }
        Action::GlobalEngine | Action::SpaceEngine => {
            let (target, field) = if matches!(action, Action::GlobalEngine) {
                (Target::Global, &m.global)
            } else {
                (Target::Space(HOME), &m.spaces[&HOME].engine)
            };
            return Ok((
                HOME,
                Command::Engine {
                    target,
                    prior: field.revision,
                    requested: next(field.value),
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
        Action::Close => Command::Close { id },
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
            let mut tree = old.tree.clone();
            let mut order = Vec::new();
            tree.visit(&mut |item| order.push(item));
            let index = order
                .iter()
                .position(|tab| *tab == id)
                .ok_or(LabError::Pair)?;
            let other = order[(index + 1) % order.len()];
            swap_tabs(&mut tree, id, other);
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
                    space: HOME,
                    prior: Some(old.revision),
                    tree: None,
                }
            } else {
                let other = flatten(m)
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
                    space: HOME,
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
                    Parent::Recovered(_) => to.parent = Parent::Root(HOME),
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
