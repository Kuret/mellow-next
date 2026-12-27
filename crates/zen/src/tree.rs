//! Zen can put several children in one row or column. Mellow stores binary
//! dividers. Preserve the order and weights by dividing contiguous runs.
use super::{
    id,
    raw::{List, Split, parse},
};
use mellow_model::{Axis, Id, Pane};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node<'a> {
    #[serde(rename = "type")]
    kind: String,
    size_in_parent: Option<f64>,
    tab_id: Option<String>,
    direction: Option<String>,
    #[serde(borrow)]
    children: Option<List<'a, 64>>,
}

struct Tree<'a> {
    grid: Id,
    members: &'a BTreeMap<String, Id>,
    seen: BTreeSet<Id>,
    dividers: u32,
}

impl Tree<'_> {
    fn leaf(&mut self, source: &str) -> Option<Pane> {
        let tab = *self.members.get(source)?;
        self.seen.insert(tab).then(|| Pane::Tab {
            pane: id(self.grid, "pane", source),
            tab,
        })
    }

    fn divide(&mut self, axis: Axis, mut chunks: Vec<(f64, Pane)>) -> Option<Pane> {
        if chunks.len() == 1 {
            return Some(chunks.pop()?.1);
        }
        let total: f64 = chunks.iter().map(|(weight, _)| weight).sum();
        let mid = chunks.len() / 2;
        if mid == 0 || !total.is_finite() || total <= 0.0 {
            return None;
        }
        let rest = chunks.split_off(mid);
        let before: f64 = chunks.iter().map(|(weight, _)| weight).sum();
        let percent = (100. * before / total).round();
        if !(1.0..=99.0).contains(&percent) || self.dividers >= 63 {
            return None;
        }
        self.dividers += 1;
        Some(Pane::Split {
            divider: id(self.grid, "divider", &self.dividers.to_string()),
            axis,
            first_percent: percent as u8,
            first: Box::new(self.divide(axis, chunks)?),
            second: Box::new(self.divide(axis, rest)?),
        })
    }

    fn restore(&mut self, raw: &RawValue, depth: usize) -> Option<(f64, Pane)> {
        if depth > 20 {
            return None;
        }
        let node: Node<'_> = parse(raw)?;
        let weight = if depth == 0 {
            100.
        } else {
            node.size_in_parent?
        };
        if !weight.is_finite() || !(0.0..=100.0).contains(&weight) || weight == 0. {
            return None;
        }
        let pane = match node.kind.as_str() {
            "leaf" if node.children.is_none() => self.leaf(&node.tab_id?)?,
            "splitter" if node.tab_id.is_none() => {
                let axis = match node.direction?.as_str() {
                    "row" => Axis::Horizontal,
                    "column" => Axis::Vertical,
                    _ => return None,
                };
                let children = node.children?.0;
                if children.len() < 2 {
                    return None;
                }
                let mut chunks = Vec::new();
                for child in children {
                    chunks.push(self.restore(child, depth + 1)?);
                }
                let total: f64 = chunks.iter().map(|(w, _)| *w).sum();
                if (total - 100.).abs() > 0.5 {
                    return None;
                }
                self.divide(axis, chunks)?
            }
            _ => return None,
        };
        Some((weight, pane))
    }

    fn legacy(&mut self, sources: &[String], layout: &str) -> Option<Pane> {
        let mut chunks = vec![];
        let axis = match layout {
            "hsep" => Axis::Vertical,
            "vsep" | "grid" => Axis::Horizontal,
            _ => return None,
        };
        if layout == "grid" && sources.len() > 2 {
            for pair in sources.chunks(2) {
                let mut cells = vec![];
                for source in pair {
                    cells.push((1., self.leaf(source)?));
                }
                chunks.push((1., self.divide(Axis::Vertical, cells)?));
            }
        } else {
            for source in sources {
                chunks.push((1., self.leaf(source)?));
            }
        }
        self.divide(axis, chunks)
    }
}

fn depth_ok(pane: &Pane, depth: u8) -> bool {
    depth <= 24
        && match pane {
            Pane::Tab { .. } => true,
            Pane::Split { first, second, .. } => {
                depth_ok(first, depth + 1) && depth_ok(second, depth + 1)
            }
        }
}

pub(super) fn restore(grid: Id, data: &Split<'_>, members: &BTreeMap<String, Id>) -> Option<Pane> {
    if members.len() < 2 || data.tabs.0.len() != members.len() {
        return None;
    }
    let sources: Vec<String> = data
        .tabs
        .0
        .iter()
        .map(|r| parse(r))
        .collect::<Option<_>>()?;
    if sources.iter().collect::<BTreeSet<_>>().len() != sources.len()
        || !sources.iter().all(|s| members.contains_key(s))
    {
        return None;
    }
    let mut tree = Tree {
        grid,
        members,
        seen: BTreeSet::new(),
        dividers: 0,
    };
    let pane = if let Some(serialized) = data.layout_tree {
        tree.restore(serialized, 0)?.1
    } else {
        tree.legacy(&sources, data.grid_type.as_deref().unwrap_or("grid"))?
    };
    (tree.seen.len() == members.len() && depth_ok(&pane, 0)).then_some(pane)
}
