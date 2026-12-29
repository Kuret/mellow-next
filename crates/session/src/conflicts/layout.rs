use super::EditReview;
use mellow_model::{Axis, Command, Id, Model, Pane, Parent};
use mellow_sync::LostEdit;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const MAX_PREVIEW: usize = 24;

fn members(tree: Option<&Pane>) -> BTreeSet<Id> {
    let mut set = BTreeSet::new();
    if let Some(tree) = tree {
        tree.visit(&mut |id| {
            set.insert(id);
        });
    }
    set
}

fn describe(tree: &Pane, labels: &BTreeMap<Id, String>, level: usize, text: &mut String) {
    match tree {
        Pane::Tab { tab, .. } => {
            text.push_str(labels.get(tab).map_or("Unavailable tab", String::as_str))
        }
        Pane::Split {
            axis,
            first_percent,
            first,
            second,
            ..
        } => {
            let (start, end) = match axis {
                Axis::Horizontal => ("Left", "Right"),
                Axis::Vertical => ("Top", "Bottom"),
            };
            for (name, percent, pane) in [
                (start, *first_percent, first),
                (end, 100 - *first_percent, second),
            ] {
                let _ = write!(text, "\n{}{name} {percent}%", "  ".repeat(level));
                if matches!(**pane, Pane::Tab { .. }) {
                    text.push_str(" · ");
                }
                describe(pane, labels, level + 1, text);
            }
        }
    }
}

fn caption(tree: Option<&Pane>, panes: usize, labels: &BTreeMap<Id, String>) -> String {
    let Some(tree) = tree else {
        return "Separate tabs".into();
    };
    let mut text = format!("{panes} panes");
    if panes <= MAX_PREVIEW {
        let mut count = 0;
        tree.visit(&mut |id| {
            if count < 3
                && let Some(title) = labels.get(&id)
            {
                let _ = write!(text, " · {title}");
                count += 1;
            }
        });
        if panes > 3 {
            text.push_str(" …");
        }
        describe(tree, labels, 0, &mut text);
    }
    text
}

fn label(model: &Model, space: Id, id: Id) -> Option<String> {
    let node = model.nodes.get(&id)?;
    if node.tab().is_none()
        || node.parent.value == Parent::Essentials
        || model.space_of(id) != Some(space)
    {
        return None;
    }
    let raw = node.label();
    let mut short: String = raw.chars().take(80).collect();
    if short.len() < raw.len() {
        short.push('…');
    }
    Some(short)
}

fn labels(model: &Model, space: Id, ids: &BTreeSet<Id>) -> BTreeMap<Id, String> {
    let mut names: BTreeMap<_, _> = ids
        .iter()
        .filter_map(|&id| Some((id, label(model, space, id)?)))
        .collect();
    let mut seen = BTreeMap::new();
    for name in names.values() {
        *seen.entry(name.clone()).or_insert(0) += 1;
    }
    // Two tabs may have identical page titles (or long common prefixes).
    // Keep their numbers the same in both descriptions.
    for (index, name) in names.values_mut().enumerate() {
        if seen[name] > 1 {
            let _ = write!(name, " ({})", index + 1);
        }
    }
    names
}

// Two independent attempts to create a split allocate different IDs. When
// adopting the other device's grid, keep its existing slots and dividers
// at matching positions, even if the orientation or tab order changes.
fn keep_slots(current: &Pane, proposed: &mut Pane) {
    match (current, proposed) {
        (Pane::Tab { pane, .. }, Pane::Tab { pane: next, .. }) => *next = *pane,
        (
            Pane::Split {
                divider,
                first,
                second,
                ..
            },
            Pane::Split {
                divider: next,
                first: left,
                second: right,
                ..
            },
        ) => {
            *next = *divider;
            keep_slots(first, left);
            keep_slots(second, right);
        }
        _ => {}
    }
}

pub(super) fn review(model: &Model, space: Id, entry: &LostEdit) -> Option<(EditReview, Command)> {
    let Command::Grid {
        id,
        space: origin,
        tree,
        ..
    } = &entry.command
    else {
        return None;
    };
    if *origin != space {
        return None;
    }
    let requested = members(tree.as_ref());
    let mut overlap = model.grids.iter().filter(|(candidate, grid)| {
        grid.space == space
            && (*candidate == id || requested.iter().any(|&tab| grid.tree.contains(tab)))
    });
    let target = overlap.next();
    let multiple = overlap.next().is_some();
    let (active, prior, current) = target.map_or((*id, None, None), |(&id, grid)| {
        (id, Some(grid.revision), Some(&grid.tree))
    });
    // A remove command never applies to a different split.
    if current.is_none() && tree.is_none() {
        return None;
    }
    let kept = members(current);
    let all: BTreeSet<_> = requested.union(&kept).copied().collect();
    let large = kept.len().max(requested.len()) > MAX_PREVIEW;
    let labels = if large {
        BTreeMap::new()
    } else {
        labels(model, space, &all)
    };
    if !large && labels.is_empty() {
        return None;
    }
    let blocked = if large {
        Some("This split has too many panes to review here. Adjust it in the sidebar.")
    } else if multiple {
        Some("These tabs now belong to different splits. Set up the split again in the sidebar.")
    } else if labels.len() != all.len() {
        Some("A tab has closed or moved out of this Space. Set up the split again in the sidebar.")
    } else if tree.is_some() && !kept.is_subset(&requested) {
        Some("The current split includes other tabs. Set up the split again in the sidebar.")
    } else if tree
        .as_ref()
        .is_some_and(|desired| model.check_grid(active, space, desired).is_err())
    {
        Some("These tabs can no longer form this split. Set up the split again in the sidebar.")
    } else {
        None
    };
    let mut proposed = tree.clone();
    if blocked.is_none()
        && active != *id
        && let (Some(original), Some(next)) = (current, &mut proposed)
    {
        keep_slots(original, next);
    }
    let current = if multiple {
        "Tabs in different splits".into()
    } else {
        caption(current, kept.len(), &labels)
    };
    let mine = caption(tree.as_ref(), requested.len(), &labels);
    if current == mine && blocked.is_none() {
        return None;
    }
    Some((
        EditReview {
            token: entry.op.to_string(),
            space: space.to_string(),
            kind: "Split layout".into(),
            revision: format!("{active}/{}", prior.unwrap_or_default()),
            current,
            mine,
            blocked: blocked.map(str::to_owned),
        },
        Command::Grid {
            id: active,
            space,
            prior,
            tree: proposed,
        },
    ))
}
