use super::EditReview;
use mellow_model::{Command, Conflict, Id, Model, Parent, Placement};
use std::fmt::Write;

// Limit long paths in very deep trees. Source and destination IDs always
// come from the stored edit, never from parsing a label.
fn path(model: &Model, mut parent: Parent, stamp: &mut String) -> Option<String> {
    let mut names = Vec::new();
    loop {
        match parent {
            Parent::Folder(id) => {
                let item = model.nodes.get(&id)?;
                let _ = write!(stamp, "/{id}/{}", item.parent.revision);
                names.push(item.label());
                parent = item.parent.value;
                if names.len() == 4 && matches!(parent, Parent::Folder(_)) {
                    names.push("…");
                    parent = Parent::Root(model.space_of(id)?);
                }
            }
            Parent::Root(space) | Parent::Recovered(space) => {
                if matches!(parent, Parent::Recovered(_)) {
                    names.push("Recovered");
                }
                let folder = &model.spaces.get(&space)?.name;
                let _ = write!(stamp, "/{space}/{}", folder.revision);
                names.push(&folder.value);
                break;
            }
            Parent::Essentials => {
                names.push("Essentials");
                break;
            }
        }
    }
    names.reverse();
    Some(names.join(" › "))
}

struct Position {
    label: String,
    at: Placement,
}

fn position(
    model: &Model,
    id: Id,
    parent: Parent,
    space: Id,
    index: usize,
    stamp: &mut String,
) -> Option<Position> {
    let siblings = model.children(parent);
    let mut others = siblings.iter().copied().filter(|v| *v != id);
    let after = index.checked_sub(1).and_then(|i| others.nth(i));
    let before = others.next();
    let route = path(model, parent, stamp)?;
    let mut label = format!("{} · {route} · position {}", model.label(id)?, index + 1);
    if let Some(next) = before {
        let _ = write!(label, " before {}", model.label(next)?);
    } else if let Some(last) = after {
        let _ = write!(label, " after {}", model.label(last)?);
    }
    for neighbor in [after, before].into_iter().flatten() {
        let _ = write!(
            stamp,
            "/{neighbor}/{}",
            model.nodes.get(&neighbor)?.parent.revision
        );
    }
    Some(Position {
        label,
        at: Placement {
            space,
            parent,
            before,
            after,
        },
    })
}

pub(super) fn review(
    model: &Model,
    space: Id,
    token: Id,
    id: Id,
    mut at: Placement,
) -> Option<(EditReview, Command)> {
    let item = model.nodes.get(&id)?;
    let from = item.parent.value;
    let source = model.space_of(id)?;
    if from != Parent::Essentials && source != space {
        return None;
    }
    let prior = item.parent.revision;
    let mut revision = format!("{prior}/{}", item.title.revision);
    let index = model.children(from).iter().position(|v| *v == id)?;
    let current = position(model, id, from, source, index, &mut revision)?.label;
    let (mine, blocked) = match model.preview_move(id, prior, at) {
        Ok(preview) if preview.parent == at.parent => {
            if from == at.parent && index == preview.index {
                return None;
            }
            let target = position(model, id, at.parent, at.space, preview.index, &mut revision)?;
            let missing_anchor = (at.before.is_some() || at.after.is_some())
                && ![at.before, at.after].into_iter().flatten().any(|neighbor| {
                    model
                        .nodes
                        .get(&neighbor)
                        .is_some_and(|node| node.parent.value == at.parent)
                });
            let reason = if !preview.affected_splits.is_empty() {
                Some(
                    "This move would break up a split. Move the item in the sidebar if you still want that change.",
                )
            } else if missing_anchor {
                Some(
                    "The original position is gone. Move the item in the sidebar to choose a new position.",
                )
            } else {
                None
            };
            // Capture the exact neighbors seen in the review, even when only
            // one of the original anchors remains.
            at = target.at;
            (target.label, reason)
        }
        Err(Conflict::Cycle) => (
            format!(
                "{} · {}",
                item.label(),
                path(model, at.parent, &mut revision)?
            ),
            Some(
                "This would put a folder inside itself. Choose another destination in the sidebar.",
            ),
        ),
        _ => (
            format!("{} · Unavailable destination", item.label()),
            Some(
                "The original folder or Space is no longer available. Choose another destination in the sidebar.",
            ),
        ),
    };
    Some((
        EditReview {
            token: token.to_string(),
            space: space.to_string(),
            revision,
            kind: if item.tab().is_some() {
                "Tab position"
            } else {
                "Folder position"
            }
            .into(),
            current,
            mine,
            blocked: blocked.map(str::to_owned),
        },
        Command::Move { id, prior, at },
    ))
}
