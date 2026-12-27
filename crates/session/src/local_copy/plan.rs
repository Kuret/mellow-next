//! Pure projection of an ordinary, local sidebar. Added items get stable
//! destination IDs. Existing items never move, change or come back to life.
use super::{LocalGroup, LocalItem};
use crate::sidebar;
use mellow_model::{Command, Engine, HOME, Id, Item, Model, Pane, Parent, Placement, Target};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Plan {
    pub group: LocalGroup,
    pub items: Vec<LocalItem>,
    destination: Id,
    engine: Option<Engine>,
    commands: Vec<Command>,
}

impl Plan {
    pub fn append(self, push: &mut dyn FnMut(Command) -> Id) -> String {
        if self.group.create_space {
            let prior = push(Command::CreateSpace {
                id: self.destination,
                name: self.group.destination,
            });
            if self.engine.is_some() {
                push(Command::Engine {
                    target: Target::Space(self.destination),
                    prior,
                    requested: self.engine,
                });
            }
        }
        for command in self.commands {
            push(command);
        }
        if self.group.essentials {
            String::new()
        } else {
            self.destination.to_string()
        }
    }
}

struct Mapping {
    space: Id,
    node: Id,
    grid: Id,
    pane: Id,
}

impl Mapping {
    fn new(source: Id, linked: Id) -> Self {
        let scope = uuid::Uuid::new_v5(&linked, source.as_bytes());
        Self {
            space: Id::new_v5(&scope, b"local-space"),
            node: Id::new_v5(&scope, b"local-item"),
            grid: Id::new_v5(&scope, b"local-grid"),
            pane: Id::new_v5(&scope, b"local-pane"),
        }
    }

    fn item(&self, id: Id) -> Id {
        Id::new_v5(&self.node, id.as_bytes())
    }

    fn tree(&self, pane: &Pane) -> Pane {
        match pane {
            Pane::Tab { pane, tab } => Pane::Tab {
                pane: Id::new_v5(&self.pane, pane.as_bytes()),
                tab: self.item(*tab),
            },
            Pane::Split {
                divider,
                axis,
                first_percent,
                first,
                second,
            } => Pane::Split {
                divider: Id::new_v5(&self.pane, divider.as_bytes()),
                axis: *axis,
                first_percent: *first_percent,
                first: Box::new(self.tree(first)),
                second: Box::new(self.tree(second)),
            },
        }
    }
}

fn available_name(original: &str, names: &mut BTreeSet<String>) -> String {
    if names.insert(original.to_lowercase()) {
        return original.to_owned();
    }
    for n in 1.. {
        let suffix = if n == 1 {
            " (local)".into()
        } else {
            format!(" (local {n})")
        };
        let end = original.floor_char_boundary(128 - suffix.len());
        let candidate = format!("{}{suffix}", original[..end].trim_end());
        if names.insert(candidate.to_lowercase()) {
            return candidate;
        }
    }
    unreachable!()
}

pub(super) fn groups(local: &Model, remote: &Model, source: Id, linked: Id) -> Vec<Plan> {
    let ids = Mapping::new(source, linked);
    let mut names = remote
        .spaces
        .values()
        .map(|s| s.name.value.to_lowercase())
        .collect();
    let mut grids = BTreeMap::<_, Vec<_>>::new();
    for (&id, grid) in &local.grids {
        grids.entry(grid.space).or_default().push((id, &grid.tree));
    }
    let mut plans = Vec::new();
    for &space in [HOME].iter().chain(&local.space_order) {
        let from = &local.spaces[&space];
        let destination = Id::new_v5(&ids.space, space.as_bytes());
        if from.roots.is_empty() && from.recovered.is_empty() {
            continue;
        }
        let existing = remote.spaces.get(&destination);
        let create = existing.is_none() && !remote.closed.contains(&destination);
        let label = if create {
            available_name(&from.name.value, &mut names)
        } else {
            existing.map(|s| s.name.value.clone()).unwrap_or_default()
        };
        let engine = existing.map_or(from.engine.value, |s| s.engine.value);
        let mut plan = Plan {
            destination,
            engine,
            group: LocalGroup {
                name: from.name.value.clone(),
                destination: label,
                create_space: create,
                engine: sidebar::name(engine),
                ..Default::default()
            },
            items: vec![],
            commands: vec![],
        };
        let mut included = BTreeMap::new();
        for (roots, parent) in [
            (&from.roots, Parent::Root(destination)),
            (&from.recovered, Parent::Recovered(destination)),
        ] {
            plan.walk(local, remote, &ids, roots, parent, &mut included);
        }
        for &(grid, tree) in grids.get(&space).into_iter().flatten() {
            let id = Id::new_v5(&ids.grid, grid.as_bytes());
            let mut members = vec![];
            tree.visit(&mut |tab| members.push(tab));
            if remote.closed.contains(&id)
                || remote.grids.contains_key(&id)
                || !members.iter().all(|tab| included.contains_key(tab))
            {
                continue;
            }
            plan.group.splits += 1;
            for member in members {
                plan.items[included[&member]].split = plan.group.splits;
            }
            plan.commands.push(Command::Grid {
                id,
                space: destination,
                prior: None,
                tree: Some(ids.tree(tree)),
            });
        }
        plans.push(plan);
    }
    if !local.essentials.is_empty() {
        let mut plan = Plan {
            destination: HOME,
            engine: None,
            group: LocalGroup {
                name: "Essentials".into(),
                destination: "Essentials".into(),
                essentials: true,
                engine: sidebar::name(None),
                ..Default::default()
            },
            items: vec![],
            commands: vec![],
        };
        plan.walk(
            local,
            remote,
            &ids,
            &local.essentials,
            Parent::Essentials,
            &mut BTreeMap::new(),
        );
        plans.push(plan);
    }
    plans
}

impl Plan {
    fn walk(
        &mut self,
        local: &Model,
        remote: &Model,
        ids: &Mapping,
        roots: &[Id],
        parent: Parent,
        included: &mut BTreeMap<Id, usize>,
    ) {
        // Arbitrary folder nesting must not consume the native thread stack.
        let first = (!remote.closed.contains(&self.destination)).then_some(parent);
        let mut stack: Vec<_> = roots.iter().rev().map(|&id| (id, first, 0u32)).collect();
        while let Some((source, parent, depth)) = stack.pop() {
            let id = ids.item(source);
            let item = &local.nodes[&source].item;
            let existing = remote.nodes.get(&id);
            let mut child = None;
            if let Some(parent) = parent
                && !remote.closed.contains(&id)
                && existing.is_none()
            {
                let at = Placement {
                    parent,
                    ..Placement::end(self.destination)
                };
                let title = local.label(source).unwrap_or_default().to_owned();
                let mut row = LocalItem {
                    title: title.clone(),
                    depth,
                    folder: matches!(item, Item::Folder(_)),
                    parent: match parent {
                        Parent::Folder(folder) => remote.label(folder).unwrap_or_default().into(),
                        _ => String::new(),
                    },
                    ..Default::default()
                };
                match item {
                    Item::Folder(_) => {
                        self.group.folders += 1;
                        child = Some(Parent::Folder(id));
                        self.commands.push(Command::Folder { id, title, at });
                    }
                    Item::Tab(tab) => {
                        self.group.tabs += 1;
                        included.insert(source, self.items.len());
                        row.url = tab.url.value.clone();
                        row.engine = sidebar::name(tab.engine.value);
                        self.commands.push(Command::Reopen {
                            id,
                            title,
                            at,
                            url: row.url.clone(),
                            engine: tab.engine.value,
                            renamed: tab.renamed,
                        });
                    }
                }
                self.items.push(row);
            } else {
                self.group.skipped += 1;
                // Repeated copies may add new children to a surviving folder,
                // but must never redirect them to another Space.
                if parent.is_some()
                    && matches!(existing.map(|n| &n.item), Some(Item::Folder(_)))
                    && remote.space_of(id) == Some(self.destination)
                {
                    child = Some(Parent::Folder(id));
                }
            }
            if let Item::Folder(children) = item {
                stack.extend(children.iter().rev().map(|&next| (next, child, depth + 1)));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_space_labels_fit_at_unicode_boundaries() {
        let local = "⛰".repeat(42);
        let mut names = BTreeSet::from([local.clone(), "journal".into()]);
        let first = available_name(&local, &mut names);
        let next = available_name(&local, &mut names);
        assert!(first.len() <= 128 && first.ends_with(" (local)"));
        assert!(next.len() <= 128 && next.ends_with(" (local 2)"));
        assert_eq!(available_name("Journal", &mut names), "Journal (local)");
    }
}
