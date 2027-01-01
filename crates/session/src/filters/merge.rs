//! Custom rules are one record per line. Saving compares three texts: what
//! the owner opened, what they made of it, and what is stored now. So a line
//! that another device added or changed meanwhile is never dropped.
use super::{COMMAND_LIMIT, LINE_LIMIT, RuleError};
use crate::LabError;
use mellow_blocking::Summary;
use mellow_model::{Command, FilterEdit, Id, RuleLine};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// The largest text worth reading. Anything above it cannot be saved.
const TEXT_LIMIT: usize = 1024 * 1024;
/// The core describes at most this many errors at once.
const ERRORS: usize = 200;

/// Lines without the empty ones at the end.
pub(super) fn split(text: &str) -> Vec<&str> {
    let mut lines: Vec<_> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines
}

/// Separate the lines that can be saved from the ones that can't.
pub(super) fn usable(
    text: &str,
    inspect: impl Fn(&str) -> Summary,
) -> Result<(Vec<&str>, Vec<RuleError>), LabError> {
    if text.len() > TEXT_LIMIT {
        return Err(LabError::RulesTooLong);
    }
    let lines = split(text);
    let mut bad = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        if line.len() > LINE_LIMIT {
            bad.insert(i, "This line is longer than 4 KB.".to_owned());
        } else if line.chars().any(|c| c.is_control() && c != '\t') {
            bad.insert(
                i,
                "This line contains a character that isn’t allowed.".to_owned(),
            );
        }
    }
    // Blank out rejected lines, so the others keep their number.
    while bad.len() < lines.len() {
        let text: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, line)| if bad.contains_key(&i) { "" } else { line })
            .collect();
        let errors = inspect(&text.join("\n")).errors;
        let (before, full) = (bad.len(), errors.len() >= ERRORS);
        for error in errors {
            let i = (error.line as usize).saturating_sub(1);
            if i < lines.len() {
                bad.entry(i).or_insert(error.reason);
            }
        }
        if !full || bad.len() == before {
            break;
        }
    }
    let good = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !bad.contains_key(i))
        .map(|(_, line)| *line)
        .collect();
    let errors = bad
        .into_iter()
        .map(|(i, reason)| RuleError {
            line: i as u32 + 1,
            reason,
        })
        .collect();
    Ok((good, errors))
}

/// For each new line, the old line it continues. Indices only ever rise.
fn continues(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - start;
    let end = (old.iter().rev().zip(new.iter().rev()))
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    let mut result = vec![None; new.len()];
    for (i, entry) in result.iter_mut().enumerate().take(start) {
        *entry = Some(i);
    }
    for i in 1..=end {
        result[new.len() - i] = Some(old.len() - i);
    }
    // Pair equal lines in the middle, then keep the longest rising run.
    let mut places: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (i, line) in old.iter().enumerate().take(old.len() - end).skip(start) {
        places.entry(line).or_default().push_back(i);
    }
    let pairs: Vec<(usize, usize)> = (start..new.len() - end)
        .filter_map(|n| Some((n, places.get_mut(new[n])?.pop_front()?)))
        .collect();
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![None; pairs.len()];
    for (i, pair) in pairs.iter().enumerate() {
        let at = tails.partition_point(|&t| pairs[t].1 < pair.1);
        previous[i] = at.checked_sub(1).map(|p| tails[p]);
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut next = tails.last().copied();
    while let Some(i) = next {
        result[pairs[i].0] = Some(pairs[i].1);
        next = previous[i];
    }
    result
}

struct Change {
    remove: Vec<Id>,
    add: Vec<RuleLine>,
    after: Option<Id>,
}

/// How many bytes an edit adds to the stored text, line breaks included.
pub(super) fn growth(current: &[RuleLine], edit: &FilterEdit) -> i64 {
    let FilterEdit::Rules { remove, add, .. } = edit else {
        return 0;
    };
    let gone: BTreeSet<_> = remove.iter().collect();
    let size = |line: &RuleLine| line.text.len() as i64 + 1;
    add.iter().map(size).sum::<i64>()
        - (current.iter().filter(|line| gone.contains(&line.id)))
            .map(size)
            .sum::<i64>()
}

fn encoded(edit: &FilterEdit) -> usize {
    serde_json::to_vec(&Command::Filter(edit.clone())).map_or(usize::MAX, |v| v.len())
}

/// Commands that turn the stored lines into the owner's text.
pub(super) fn edits(
    current: &[RuleLine],
    opened: &[&str],
    text: &[&str],
) -> Result<Vec<FilterEdit>, LabError> {
    let stored: Vec<_> = current.iter().map(|line| line.text.as_str()).collect();
    // Which stored line each opened line still is, if nobody changed it.
    let mut now = vec![None; opened.len()];
    let mut elsewhere: HashMap<&str, usize> = HashMap::new();
    for (i, old) in continues(opened, &stored).into_iter().enumerate() {
        match old {
            Some(old) => now[old] = Some(current[i].id),
            None => *elsewhere.entry(stored[i]).or_default() += 1,
        }
    }
    let mut changes: Vec<Change> = Vec::new();
    let mut after = None;
    let (mut old, mut new) = (0, 0);
    let kept = continues(opened, text)
        .into_iter()
        .enumerate()
        .filter_map(|(n, o)| Some((o?, n)));
    for (o, n) in kept.chain([(opened.len(), text.len())]) {
        let remove: Vec<_> = now[old..o].iter().flatten().copied().collect();
        let mut add = Vec::new();
        for line in &text[new..n] {
            // Both devices typed this line. It is already there.
            if !line.trim().is_empty()
                && let Some(count) = elsewhere.get_mut(line).filter(|count| **count > 0)
            {
                *count -= 1;
                continue;
            }
            add.push(RuleLine {
                id: Id::new_v4(),
                text: (*line).into(),
            });
        }
        if !remove.is_empty() || !add.is_empty() {
            changes.push(Change { remove, add, after });
        }
        if let Some(id) = now.get(o).copied().flatten() {
            after = Some(id);
        }
        (old, new) = (o + 1, n + 1);
    }
    let mut result: Vec<Vec<FilterEdit>> = changes.into_iter().map(commands).collect();
    // Shrink first. Then the total never passes the limit on the way to a
    // text that fits. Each change has its own place, so order is free.
    result.sort_by_cached_key(|edits| edits.iter().map(|e| growth(current, e)).sum::<i64>());
    let result: Vec<_> = result.into_iter().flatten().collect();
    if result.iter().any(|edit| encoded(edit) > COMMAND_LIMIT) {
        return Err(LabError::RulesTooLong);
    }
    Ok(result)
}

/// One change as few commands. A line and its replacement share a command.
fn commands(change: Change) -> Vec<FilterEdit> {
    const REMOVAL: usize = 39;
    let room = COMMAND_LIMIT - 256;
    let cost = |line: &RuleLine| serde_json::to_vec(line).map_or(room, |v| v.len() + 1);
    let mut result = Vec::new();
    let mut after = change.after;
    let (mut remove, mut add) = (Vec::new(), Vec::new());
    let mut size = 0;
    for id in change.remove {
        if size + REMOVAL > room {
            result.push(FilterEdit::Rules {
                remove: std::mem::take(&mut remove),
                add: vec![],
                after: None,
            });
            size = 0;
        }
        size += REMOVAL;
        remove.push(id);
    }
    for line in change.add {
        let bytes = cost(&line);
        if size + bytes > room {
            let last = add.last().map(|line: &RuleLine| line.id);
            result.push(FilterEdit::Rules {
                remove: std::mem::take(&mut remove),
                add: std::mem::take(&mut add),
                after,
            });
            after = last.or(after);
            size = 0;
        }
        size += bytes;
        add.push(line);
    }
    result.push(FilterEdit::Rules { remove, add, after });
    result
}
