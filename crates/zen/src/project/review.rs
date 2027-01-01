//! These checks follow the planner's use of the destination model. The
//! chooser and final confirmation must agree on which changes are safe.
use super::Plan;
use mellow_model::{Command, Id, Item, Model, Node, Parent, Tab};
use std::{collections::BTreeSet, sync::Arc};

impl Plan {
    /// An acknowledgement can replace the optimistic model with an identical
    /// one. Other than that, only unrelated pages may have refreshed.
    pub fn still_applies(&self, reviewed: &Model, current: &Model) -> bool {
        std::ptr::eq(reviewed, current)
            || reviewed == current
            || named(&self.commands).is_some_and(|ids| still_reviewed(reviewed, current, &ids))
    }
}

/// Every object a reviewed plan names: what it creates, where it puts it and
/// the siblings it anchors to. `None` means that the plan holds a command
/// this review cannot account for, so only an identical model will do.
fn named(commands: &[Command]) -> Option<BTreeSet<Id>> {
    let mut ids = BTreeSet::new();
    for command in commands {
        let at = match command {
            Command::CreateSpace { id, .. } => {
                ids.insert(*id);
                continue;
            }
            Command::Folder { id, at, .. } | Command::Reopen { id, at, .. } => {
                ids.insert(*id);
                at
            }
            Command::Grid {
                id,
                space,
                prior: None,
                tree: Some(tree),
            } => {
                ids.extend([*id, *space]);
                tree.visit(&mut |tab| {
                    ids.insert(tab);
                });
                continue;
            }
            _ => return None,
        };
        ids.insert(at.space);
        ids.extend(at.before.into_iter().chain(at.after));
        match at.parent {
            Parent::Essentials => {}
            Parent::Root(id) | Parent::Recovered(id) | Parent::Folder(id) => {
                ids.insert(id);
            }
        }
    }
    Some(ids)
}

/// A page keeps loading while its owner reads a review. Its committed
/// address and document title are content the importer never reads, so they
/// alone may differ, and only on a tab the plan does not name. The name,
/// place, engine and every revision that guards them must be the reviewed
/// ones. Spell out each field: a new one must be classified here first.
fn refreshed(old: &Node, new: &Node) -> bool {
    let Node {
        title,
        parent,
        item:
            Item::Tab(Tab {
                page_title: _,
                renamed,
                url: _,
                engine,
            }),
    } = old
    else {
        return false;
    };
    matches!(&new.item, Item::Tab(tab) if tab.renamed == *renamed && tab.engine == *engine)
        && new.title == *title
        && new.parent == *parent
}

/// The plan, its counts and its destination depend only on which objects
/// exist and where they are. Anything else that changed needs a new review.
fn still_reviewed(base: &Model, now: &Model, named: &BTreeSet<Id>) -> bool {
    let Model {
        global,
        filters,
        password_accounts,
        essentials,
        spaces,
        space_order,
        protected,
        nodes,
        grids,
        closed,
    } = base;
    (
        global,
        filters,
        password_accounts,
        essentials,
        spaces,
        space_order,
        protected,
        grids,
        closed,
    ) == (
        &now.global,
        &now.filters,
        &now.password_accounts,
        &now.essentials,
        &now.spaces,
        &now.space_order,
        &now.protected,
        &now.grids,
        &now.closed,
    ) && nodes.len() == now.nodes.len()
        && nodes
            .iter()
            .zip(&now.nodes)
            .all(|((id, old), (other, new))| {
                id == other
                    && (Arc::ptr_eq(old, new)
                        || old == new
                        || !named.contains(id) && refreshed(old, new))
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_password_directory_requires_a_new_review() {
        use mellow_model::{PasswordEdit, PasswordSelector};
        let base = Model::default();
        let mut now = base.clone();
        let account = PasswordEdit::Account {
            id: Id::new_v4(),
            prior: None,
            selector: Some(PasswordSelector { name: None }),
        };
        now.apply(Id::new_v4(), &Command::Password(account))
            .unwrap();
        assert!(!still_reviewed(&base, &now, &BTreeSet::new()));
    }
    #[test]
    fn changed_filters_require_a_new_review() {
        let base = Model::default();
        let mut now = base.clone();
        now.filters.enabled.value = false;
        assert!(!still_reviewed(&base, &now, &BTreeSet::new()));
    }
    #[test]
    fn only_additive_commands_can_survive_a_page_refresh() {
        use mellow_model::{Axis, Pane, Placement};
        let id = Id::new_v4;
        let at = Placement {
            after: Some(id()),
            ..Placement::end(id())
        };
        let tree = Pane::Split {
            divider: id(),
            axis: Axis::Horizontal,
            first_percent: 50,
            first: Box::new(Pane::Tab {
                pane: id(),
                tab: id(),
            }),
            second: Box::new(Pane::Tab {
                pane: id(),
                tab: id(),
            }),
        };
        let grid = |prior, tree| Command::Grid {
            id: id(),
            space: at.space,
            prior,
            tree,
        };
        let folder = Command::Folder {
            id: id(),
            title: "Later".into(),
            at,
        };
        let additions = [folder.clone(), grid(None, Some(tree.clone()))];
        let ids = named(&additions).unwrap();
        assert_eq!(ids.len(), 6);
        assert!(ids.contains(&at.after.unwrap()) && ids.contains(&at.space));
        for other in [
            Command::close(id()),
            grid(Some(id()), Some(tree)),
            grid(None, None),
            Command::Navigate {
                id: id(),
                prior: id(),
                url: "https://clock.test/".into(),
            },
        ] {
            assert!(named(&[folder.clone(), other]).is_none());
        }
    }
}
