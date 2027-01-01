//! A deterministic model for a single privacy boundary. Revisions are editing operation IDs.
//! The relay decides delivery order. Local time and renderer state are never inputs.
mod engine;
mod filters;
mod grid;
mod passwords;

pub use engine::*;
pub use filters::*;
pub use grid::*;
pub use passwords::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use thiserror::Error;
pub use uuid::Uuid as Id;
pub type Revision = Id;
pub const HOME: Id = Id::nil();

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Field<T> {
    pub value: T,
    pub revision: Revision,
}

impl<T> Field<T> {
    fn new(value: T, revision: Revision) -> Self {
        Self { value, revision }
    }
    fn replace(&mut self, value: T, prior: Revision, revision: Revision) -> Result<(), Conflict> {
        if prior != self.revision {
            return Err(Conflict::Stale);
        }
        *self = Self::new(value, revision);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum Parent {
    Essentials,
    Root(Id),
    Recovered(Id),
    Folder(Id),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub space: Id,
    pub parent: Parent,
    pub before: Option<Id>,
    pub after: Option<Id>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MovePreview {
    pub parent: Parent,
    pub index: usize,
    /// All layouts that would lose a pane, including panes nested under a moved folder.
    pub affected_splits: Vec<Id>,
}

impl Placement {
    fn index(self, siblings: &[Id], exclude: Option<Id>) -> usize {
        let find = |target: Id| {
            siblings
                .iter()
                .filter(|v| Some(**v) != exclude)
                .position(|v| *v == target)
        };
        self.before
            .and_then(find)
            .or_else(|| self.after.and_then(find).map(|i| i + 1))
            .unwrap_or_else(|| {
                siblings.len() - usize::from(exclude.is_some_and(|id| siblings.contains(&id)))
            })
    }

    pub fn end(space: Id) -> Self {
        Self {
            space,
            parent: Parent::Root(space),
            before: None,
            after: None,
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// A page title never competes with a name the user chose.
    #[serde(default)]
    pub page_title: Option<String>,
    #[serde(default)]
    pub renamed: bool,
    pub url: Field<String>,
    #[serde(with = "engine::wire::field")]
    pub engine: Field<Option<Engine>>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Tab(Tab),
    Folder(Vec<Id>),
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub title: Field<String>,
    pub parent: Field<Parent>,
    pub item: Item,
}

impl Node {
    pub fn tab(&self) -> Option<&Tab> {
        match &self.item {
            Item::Tab(tab) => Some(tab),
            Item::Folder(_) => None,
        }
    }

    pub fn label(&self) -> &str {
        match &self.item {
            Item::Tab(tab) if !tab.renamed => {
                tab.page_title.as_deref().unwrap_or(&self.title.value)
            }
            _ => &self.title.value,
        }
    }

    /// A traversal already knows the Space containing this row. Essentials
    /// follow the global preference even when displayed inside another Space.
    pub fn requested_in(&self, space: &Space, global: Option<Engine>) -> Option<Engine> {
        let local = (self.parent.value != Parent::Essentials)
            .then_some(space.engine.value)
            .flatten();
        self.tab()?.engine.value.or(local).or(global)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Space {
    #[serde(default, skip_serializing_if = "SpacePasswords::is_default")]
    pub passwords: SpacePasswords,
    #[serde(
        default = "filters::inherit",
        skip_serializing_if = "filters::inherited"
    )]
    pub filters: Field<Option<bool>>,
    #[serde(default = "home_name")]
    pub name: Field<String>,
    #[serde(with = "engine::wire::field")]
    pub engine: Field<Option<Engine>>,
    pub roots: Vec<Id>,
    pub recovered: Vec<Id>,
}

fn home_name() -> Field<String> {
    Field::new("Personal".into(), HOME)
}

impl Space {
    fn new(revision: Revision) -> Self {
        Self {
            passwords: SpacePasswords::default(),
            filters: filters::inherit(),
            name: if revision.is_nil() {
                home_name()
            } else {
                Field::new("New Space".into(), revision)
            },
            engine: Field::new(None, revision),
            roots: vec![],
            recovered: vec![],
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Global,
    Space(Id),
    Tab(Id),
}

/// A child stream has an opaque directory entry and its own random key.
/// The wrapping policy is immutable. Names and tabs live only in the child.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProtectedSpace {
    pub id: Id,
    pub epoch: Id,
    pub format: u8,
    pub salt: [u8; 16],
    pub wrapped: String,
}

impl ProtectedSpace {
    /// Existing password-protected spaces retain format 1 byte for byte.
    pub const PASSWORD: u8 = 1;
    /// A separate partition openable by the ordinary device vault.
    pub const VAULT: u8 = 2;

    pub fn valid(&self) -> bool {
        !self.id.is_nil()
            && !self.epoch.is_nil()
            && self.id != self.epoch
            && matches!(self.format, Self::PASSWORD | Self::VAULT)
            && (56..=256).contains(&self.wrapped.len())
            && self
                .wrapped
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }
}

/// Optional undo hint, carried only inside an encrypted Close. An older
/// reader still applies each close independently. These bounds never grant
/// permission to remove another object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloseGroup {
    pub first: Id,
    pub index: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum Command {
    Filter(FilterEdit),
    Password(PasswordEdit),
    Protect(ProtectedSpace),
    NewSpace {
        id: Id,
    },
    CreateSpace {
        id: Id,
        name: String,
    },
    RenameSpace {
        id: Id,
        prior: Revision,
        name: String,
    },
    RemoveEmptySpace {
        id: Id,
        prior: Revision,
    },
    Open {
        id: Id,
        title: String,
        url: String,
        at: Placement,
    },
    Reopen {
        id: Id,
        at: Placement,
        title: String,
        url: String,
        renamed: bool,
        #[serde(flatten, with = "engine::wire::choice")]
        engine: Option<Engine>,
    },
    Folder {
        id: Id,
        title: String,
        at: Placement,
    },
    Move {
        id: Id,
        prior: Revision,
        at: Placement,
    },
    Rename {
        id: Id,
        prior: Revision,
        title: String,
    },
    Navigate {
        id: Id,
        prior: Revision,
        url: String,
    },
    DocumentTitle {
        id: Id,
        navigation: Revision,
        title: String,
    },
    Close {
        id: Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<CloseGroup>,
    },
    Engine {
        target: Target,
        prior: Revision,
        #[serde(flatten, with = "engine::wire::requested")]
        requested: Option<Engine>,
    },
    Compare(Comparison),
    Grid {
        id: Id,
        space: Id,
        prior: Option<Revision>,
        tree: Option<Pane>,
    },
}

impl Command {
    pub fn close(id: Id) -> Self {
        Self::Close { id, group: None }
    }
}

#[derive(Debug, Clone, Copy, Error, Eq, PartialEq, Serialize, Deserialize)]
pub enum Conflict {
    #[error("The item is missing or closed.")]
    Missing,
    #[error("The ID is already in use.")]
    Reused,
    #[error("Another device changed this field.")]
    Stale,
    #[error("A folder cannot contain itself.")]
    Cycle,
    #[error("The layout has invalid or duplicate panes.")]
    InvalidGrid,
    #[error("The edit is invalid.")]
    Invalid,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Model {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub password_accounts: BTreeMap<Id, Field<Option<PasswordSelector>>>,
    #[serde(default, skip_serializing_if = "Filters::is_default")]
    pub filters: Filters,
    #[serde(with = "engine::wire::field")]
    pub global: Field<Option<Engine>>,
    #[serde(default)]
    pub essentials: Vec<Id>,
    pub spaces: BTreeMap<Id, Space>,
    /// Creation order after the fixed home Space. Renaming a Space must
    /// never move its position in the pager.
    #[serde(default)]
    pub space_order: Vec<Id>,
    #[serde(default)]
    pub protected: Vec<ProtectedSpace>,
    // Replicas publish immutable snapshots while accepting local edits.
    // Share unmodified rows between them, including their titles and URLs.
    pub nodes: BTreeMap<Id, Arc<Node>>,
    pub grids: BTreeMap<Id, Grid>,
    pub closed: BTreeSet<Id>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            password_accounts: BTreeMap::new(),
            filters: Filters::default(),
            global: Field::new(None, HOME),
            essentials: vec![],
            spaces: [(HOME, Space::new(HOME))].into(),
            space_order: vec![],
            protected: vec![],
            nodes: BTreeMap::new(),
            grids: BTreeMap::new(),
            closed: BTreeSet::new(),
        }
    }
}

fn valid_space(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 128 && valid_title(name)
}

fn valid_title(title: &str) -> bool {
    title.len() <= 1024 && !title.chars().any(char::is_control)
}

fn valid_url(value: &str) -> bool {
    mellow_address::parse_web(value).is_some()
}

impl Model {
    pub fn children(&self, parent: Parent) -> &[Id] {
        match parent {
            Parent::Essentials => Some(self.essentials.as_slice()),
            Parent::Root(id) => self.spaces.get(&id).map(|s| s.roots.as_slice()),
            Parent::Recovered(id) => self.spaces.get(&id).map(|s| s.recovered.as_slice()),
            Parent::Folder(id) => self.nodes.get(&id).and_then(|node| match &node.item {
                Item::Folder(items) => Some(items.as_slice()),
                _ => None,
            }),
        }
        .unwrap_or_default()
    }

    fn node_mut(&mut self, id: &Id) -> Option<&mut Node> {
        self.nodes.get_mut(id).map(Arc::make_mut)
    }

    fn children_mut(&mut self, parent: Parent) -> &mut Vec<Id> {
        match parent {
            Parent::Essentials => &mut self.essentials,
            Parent::Root(id) => &mut self.spaces.get_mut(&id).unwrap().roots,
            Parent::Recovered(id) => &mut self.spaces.get_mut(&id).unwrap().recovered,
            Parent::Folder(id) => match &mut self.node_mut(&id).unwrap().item {
                Item::Folder(children) => children,
                _ => unreachable!("checked folder"),
            },
        }
    }

    pub fn space_of(&self, mut id: Id) -> Option<Id> {
        for _ in 0..self.nodes.len() {
            match self.nodes.get(&id)?.parent.value {
                Parent::Essentials => return Some(HOME),
                Parent::Root(space) | Parent::Recovered(space) => return Some(space),
                Parent::Folder(folder) => id = folder,
            }
        }
        None
    }

    pub fn label(&self, id: Id) -> Option<&str> {
        Some(self.nodes.get(&id)?.label())
    }

    pub fn tab(&self, id: Id) -> Option<&Tab> {
        self.nodes.get(&id)?.tab()
    }

    pub fn requested(&self, id: Id) -> Option<Engine> {
        self.requested_with_default(id, self.global.value)
    }

    /// The vault-wide default can belong to a different encrypted stream.
    pub fn requested_with_default(&self, id: Id, global: Option<Engine>) -> Option<Engine> {
        let node = self.nodes.get(&id)?;
        let space = self.spaces.get(&self.space_of(id)?)?;
        node.requested_in(space, global)
    }

    fn tab_mut(&mut self, id: Id) -> Result<&mut Tab, Conflict> {
        match &mut self.node_mut(&id).ok_or(Conflict::Missing)?.item {
            Item::Tab(tab) => Ok(tab),
            _ => Err(Conflict::Invalid),
        }
    }

    fn unused(&self, id: Id) -> Result<(), Conflict> {
        if self.nodes.contains_key(&id)
            || self.closed.contains(&id)
            || self.grids.contains_key(&id)
            || self.spaces.contains_key(&id)
            || self.protected.iter().any(|entry| entry.id == id)
        {
            return Err(Conflict::Reused);
        }
        Ok(())
    }

    fn destination(&self, at: Placement) -> Result<Parent, Conflict> {
        if !self.spaces.contains_key(&at.space) {
            return Err(Conflict::Missing);
        }
        match at.parent {
            Parent::Essentials => Ok(at.parent),
            Parent::Root(id) | Parent::Recovered(id) if id == at.space => Ok(at.parent),
            Parent::Folder(id) if self.closed.contains(&id) => Ok(Parent::Recovered(at.space)),
            Parent::Folder(id)
                if self.space_of(id) == Some(at.space)
                    && matches!(self.nodes[&id].item, Item::Folder(_)) =>
            {
                Ok(at.parent)
            }
            _ => Err(Conflict::Invalid),
        }
    }

    fn link(&mut self, id: Id, parent: Parent, at: Placement) {
        let list = self.children_mut(parent);
        let index = at.index(list, None);
        list.insert(index, id);
    }

    fn insert(
        &mut self,
        id: Id,
        at: Placement,
        title: &str,
        item: Item,
        rev: Revision,
    ) -> Result<(), Conflict> {
        self.unused(id)?;
        if !valid_title(title) || (at.parent == Parent::Essentials && !matches!(item, Item::Tab(_)))
        {
            return Err(Conflict::Invalid);
        }
        let parent = self.destination(at)?;
        self.nodes.insert(
            id,
            Arc::new(Node {
                title: Field::new(title.into(), rev),
                parent: Field::new(parent, rev),
                item,
            }),
        );
        self.link(id, parent, at);
        Ok(())
    }

    fn move_target(
        &self,
        id: Id,
        prior: Revision,
        at: Placement,
    ) -> Result<(Parent, Option<BTreeSet<Id>>), Conflict> {
        let current = &self.nodes.get(&id).ok_or(Conflict::Missing)?.parent;
        if current.revision != prior {
            return Err(Conflict::Stale);
        }
        let parent = self.destination(at)?;
        if parent == Parent::Essentials && self.tab(id).is_none() {
            return Err(Conflict::Invalid);
        }
        let subtree = self.subtree(id);
        if matches!(parent, Parent::Folder(other) if subtree.contains(&other)) {
            return Err(Conflict::Cycle);
        }
        let leaving = self.space_of(id) != Some(at.space) || parent == Parent::Essentials;
        Ok((parent, leaving.then_some(subtree)))
    }

    /// Use the same neighbor precedence and cycle checks as a committed move.
    /// The moving item does not take up a place in its destination list.
    pub fn preview_move(
        &self,
        id: Id,
        prior: Revision,
        at: Placement,
    ) -> Result<MovePreview, Conflict> {
        let (parent, leaving) = self.move_target(id, prior, at)?;
        let mut affected_splits = Vec::new();
        if let Some(removed) = leaving {
            for (&grid_id, grid) in &self.grids {
                let mut affected = false;
                grid.tree
                    .visit(&mut |tab| affected |= removed.contains(&tab));
                if affected {
                    affected_splits.push(grid_id);
                }
            }
        }
        Ok(MovePreview {
            parent,
            index: at.index(self.children(parent), Some(id)),
            affected_splits,
        })
    }

    fn move_item(
        &mut self,
        id: Id,
        prior: Revision,
        at: Placement,
        rev: Revision,
    ) -> Result<(), Conflict> {
        let (parent, leaving) = self.move_target(id, prior, at)?;
        if let Some(subtree) = leaving {
            self.prune_grids(&subtree, rev);
        }
        let from = self.nodes[&id].parent.value;
        self.children_mut(from).retain(|v| *v != id);
        self.link(id, parent, at);
        self.node_mut(&id).unwrap().parent = Field::new(parent, rev);
        Ok(())
    }

    fn close(&mut self, id: Id, rev: Revision) -> Result<(), Conflict> {
        if self.closed.contains(&id) {
            return Ok(());
        }
        let space = self.space_of(id).ok_or(Conflict::Missing)?;
        let node = Arc::unwrap_or_clone(self.nodes.remove(&id).unwrap());
        self.children_mut(node.parent.value).retain(|v| *v != id);
        if let Item::Folder(children) = node.item {
            for child in &children {
                self.node_mut(child).unwrap().parent = Field::new(Parent::Recovered(space), rev);
            }
            self.children_mut(Parent::Recovered(space)).extend(children);
        }
        self.prune_grids(&[id].into(), rev);
        self.closed.insert(id);
        Ok(())
    }
}
impl Model {
    /// A rejected command must leave the entire model unchanged.
    pub fn apply(&mut self, rev: Revision, command: &Command) -> Result<(), Conflict> {
        if rev.is_nil() {
            return Err(Conflict::Invalid);
        }
        match *command {
            Command::Password(ref edit) => self.edit_passwords(rev, edit)?,
            Command::Filter(ref edit) => {
                if serde_json::to_vec(command)
                    .map_err(|_| Conflict::Invalid)?
                    .len()
                    > 32 * 1024
                {
                    return Err(Conflict::Invalid);
                }
                self.edit_filters(rev, edit)?;
            }
            Command::Protect(ref entry) => {
                if !entry.valid() || self.protected.len() >= 64 {
                    return Err(Conflict::Invalid);
                }
                self.unused(entry.id)?;
                self.protected.push(entry.clone());
            }
            Command::NewSpace { id } => {
                self.unused(id)?;
                self.spaces.insert(id, Space::new(rev));
                self.space_order.push(id);
            }
            Command::CreateSpace { id, ref name } => {
                if !valid_space(name) {
                    return Err(Conflict::Invalid);
                }
                self.unused(id)?;
                let mut space = Space::new(rev);
                space.name.value.clone_from(name);
                self.spaces.insert(id, space);
                self.space_order.push(id);
            }
            Command::RenameSpace {
                id,
                prior,
                ref name,
            } => {
                if !valid_space(name) {
                    return Err(Conflict::Invalid);
                }
                let space = self.spaces.get_mut(&id).ok_or(Conflict::Missing)?;
                space.name.replace(name.clone(), prior, rev)?;
            }
            Command::RemoveEmptySpace { id, prior } => {
                let space = self.spaces.get(&id).ok_or(Conflict::Missing)?;
                if id == HOME || !space.roots.is_empty() || !space.recovered.is_empty() {
                    return Err(Conflict::Invalid);
                }
                if space.name.revision != prior {
                    return Err(Conflict::Stale);
                }
                self.spaces.remove(&id);
                self.space_order.retain(|other| *other != id);
                self.closed.insert(id);
            }
            Command::Open {
                id,
                ref title,
                ref url,
                at,
            }
            | Command::Reopen {
                id,
                ref title,
                ref url,
                at,
                ..
            } => {
                let (engine, renamed) = match *command {
                    Command::Reopen {
                        engine, renamed, ..
                    } => (engine, renamed),
                    _ => (None, false),
                };
                if !valid_url(url) {
                    return Err(Conflict::Invalid);
                }
                self.insert(
                    id,
                    at,
                    title,
                    Item::Tab(Tab {
                        page_title: None,
                        renamed,
                        url: Field::new(url.clone(), rev),
                        engine: Field::new(engine, rev),
                    }),
                    rev,
                )?;
            }
            Command::Folder { id, ref title, at } => {
                self.insert(id, at, title, Item::Folder(vec![]), rev)?
            }
            Command::Move { id, prior, at } => self.move_item(id, prior, at, rev)?,
            Command::Rename {
                id,
                prior,
                ref title,
            } => {
                if !valid_title(title) {
                    return Err(Conflict::Invalid);
                }
                let node = self.node_mut(&id).ok_or(Conflict::Missing)?;
                node.title.replace(title.clone(), prior, rev)?;
                if let Item::Tab(tab) = &mut node.item {
                    tab.renamed = true;
                }
            }
            Command::Navigate { id, prior, ref url } => {
                let page = mellow_address::page(url).ok_or(Conflict::Invalid)?;
                let tab = self.tab_mut(id)?;
                tab.url.replace(url.clone(), prior, rev)?;
                tab.page_title = Some(page.host);
            }
            Command::DocumentTitle {
                id,
                navigation,
                ref title,
            } => {
                if title.is_empty() || !valid_title(title) {
                    return Err(Conflict::Invalid);
                }
                let tab = self.tab_mut(id)?;
                // Delayed metadata is disposable. A no-op keeps a page that
                // finished loading offline from generating a user conflict.
                if tab.url.revision == navigation && !tab.renamed {
                    tab.page_title = Some(title.clone());
                }
            }
            Command::Close { id, .. } => self.close(id, rev)?,
            Command::Engine {
                target,
                prior,
                requested,
            } => {
                let field = match target {
                    Target::Global => &mut self.global,
                    Target::Space(id) => {
                        &mut self.spaces.get_mut(&id).ok_or(Conflict::Missing)?.engine
                    }
                    Target::Tab(id) => &mut self.tab_mut(id)?.engine,
                };
                field.replace(requested, prior, rev)?;
            }
            Command::Compare(ref pair) => self.compare(pair, rev)?,
            Command::Grid {
                id,
                space,
                prior,
                ref tree,
            } => {
                let existing = self.grids.get(&id);
                if existing.map(|g| g.revision) != prior
                    || existing.is_some_and(|g| g.space != space)
                {
                    return Err(Conflict::Stale);
                }
                if prior.is_none() {
                    self.unused(id)?;
                }
                if let Some(tree) = tree {
                    self.check_grid(id, space, tree)?;
                    self.grids.insert(
                        id,
                        Grid {
                            space,
                            revision: rev,
                            tree: tree.clone(),
                        },
                    );
                } else {
                    self.grids.remove(&id).ok_or(Conflict::Missing)?;
                    self.closed.insert(id);
                }
            }
        }
        Ok(())
    }

    /// Check imported checkpoints before exposing their contents to a client.
    pub fn validate(&self) -> Result<(), Conflict> {
        if !self.valid_passwords()
            || !self.filters.valid()
            || !self.spaces.contains_key(&HOME)
            || self.space_order.len() + 1 != self.spaces.len()
            || self
                .space_order
                .iter()
                .any(|id| *id == HOME || !self.spaces.contains_key(id))
            || self.space_order.iter().collect::<BTreeSet<_>>().len() != self.space_order.len()
            || self.spaces.values().any(|s| !valid_space(&s.name.value))
        {
            return Err(Conflict::Invalid);
        }
        let mut refs = BTreeSet::new();
        if self.protected.len() > 64
            || self.protected.iter().any(|e| {
                !e.valid()
                    || !refs.insert(e.id)
                    || self.nodes.contains_key(&e.id)
                    || self.closed.contains(&e.id)
                    || self.grids.contains_key(&e.id)
                    || self.spaces.contains_key(&e.id)
            })
        {
            return Err(Conflict::Invalid);
        }
        let mut visited = BTreeSet::new();
        let mut parents: Vec<_> = self
            .spaces
            .keys()
            .flat_map(|id| [Parent::Root(*id), Parent::Recovered(*id)])
            .collect();
        parents.push(Parent::Essentials);
        while let Some(parent) = parents.pop() {
            for id in self.children(parent) {
                if !visited.insert(*id)
                    || self.closed.contains(id)
                    || self.spaces.contains_key(id)
                    || self.grids.contains_key(id)
                {
                    return Err(Conflict::Reused);
                }
                let node = self.nodes.get(id).ok_or(Conflict::Missing)?;
                if node.parent.value != parent || !valid_title(&node.title.value) {
                    return Err(Conflict::Invalid);
                }
                match &node.item {
                    Item::Tab(tab)
                        if !valid_url(&tab.url.value)
                            || tab.page_title.as_deref().is_some_and(|s| !valid_title(s)) =>
                    {
                        return Err(Conflict::Invalid);
                    }
                    Item::Folder(_) if parent == Parent::Essentials => {
                        return Err(Conflict::Invalid);
                    }
                    Item::Folder(_) => parents.push(Parent::Folder(*id)),
                    _ => {}
                }
            }
        }
        if visited.len() != self.nodes.len()
            || self
                .spaces
                .keys()
                .any(|id| self.grids.contains_key(id) || self.closed.contains(id))
        {
            return Err(Conflict::Invalid);
        }
        for (&id, grid) in &self.grids {
            if self.closed.contains(&id) {
                return Err(Conflict::Reused);
            }
            self.check_grid(id, grid.space, &grid.tree)?;
        }
        Ok(())
    }
}
