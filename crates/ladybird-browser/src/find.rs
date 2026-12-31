//! Keep the search term in Mellow. Ladybird has no isolated script realm
//! for this API, so only numeric locations can be sent to a page.
use crate::browser::{Rejected, Window};
use anyhow::Result;

const FIND: &str = include_str!("find.js");
const MAX_MATCHES: usize = 10_000;

type Run = (u32, u32, String);
type Slice = (Vec<Run>, Option<(u32, u32)>);

#[derive(Clone, Copy, PartialEq, Debug)]
struct Hit {
    node: u32,
    start: u32,
    end: u32,
}

fn matches(hits: &mut Vec<Hit>, query: &str, node: u32, offset: u32, text: &str) {
    // DOM Ranges count UTF-16 code units. Folded characters can occupy a
    // different number of bytes and even expand into multiple characters.
    let mut folded = String::new();
    let mut positions = Vec::new();
    let mut utf16 = offset;
    for c in text.chars() {
        positions.push((folded.len(), utf16));
        folded.extend(c.to_lowercase());
        utf16 = utf16.saturating_add(c.len_utf16() as u32);
    }
    positions.push((folded.len(), utf16));
    let position = |byte| {
        positions
            .binary_search_by_key(&byte, |p| p.0)
            .ok()
            .map(|i| positions[i].1)
    };
    for (byte, _) in folded.match_indices(query) {
        if hits.len() == MAX_MATCHES {
            break;
        }
        if let (Some(start), Some(end)) = (position(byte), position(byte + query.len())) {
            hits.push(Hit { node, start, end });
        }
    }
}

#[derive(Default)]
pub struct Find {
    index: usize,
}

impl Find {
    pub fn run(
        &mut self,
        window: &mut Window<'_>,
        query: &str,
        forward: bool,
        next: bool,
    ) -> Result<(u32, u32)> {
        let result = self.search(window, query, forward, next);
        match result {
            Err(error) if error.is::<Rejected>() => Ok((0, 0)),
            other => other,
        }
    }

    fn search(
        &mut self,
        window: &mut Window<'_>,
        query: &str,
        forward: bool,
        next: bool,
    ) -> Result<(u32, u32)> {
        let query = query
            .chars()
            .flat_map(char::to_lowercase)
            .collect::<String>();
        let mut hits = vec![];
        if !query.is_empty() {
            let mut cursor = (0, 0);
            let mut partial: Option<(u32, String)> = None;
            // Bound work even if a script keeps changing the document.
            for _ in 0..24 {
                let (node, from) = cursor;
                let reply = window.evaluate(&format!("{FIND}({node},{from},false,0)"))?;
                let Some((runs, more)) = reply
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Slice>(s).ok())
                else {
                    return Ok((0, 0));
                };
                for (id, offset, mut text) in runs {
                    if let Some((prior, mut leading)) = partial.take()
                        && prior == id
                        && offset != 0
                    {
                        leading.push_str(&text);
                        text = leading;
                    }
                    if more.is_some_and(|(node, offset)| node == id && offset != 0) {
                        partial = Some((id, text));
                    } else {
                        matches(&mut hits, &query, id, 0, &text);
                    }
                }
                let Some(after) = more else { break };
                if after <= cursor || hits.len() == MAX_MATCHES {
                    break;
                }
                cursor = after;
            }
            if let Some((id, text)) = partial {
                matches(&mut hits, &query, id, 0, &text);
            }
        }
        let count = hits.len();
        if count == 0 {
            self.index = 0;
            window.evaluate(&format!("{FIND}(-1,0,false,0)"))?;
            return Ok((0, 0));
        }
        self.index = match (forward, next) {
            (true, false) => 0,
            (false, false) => count - 1,
            (true, true) => (self.index + 1) % count,
            (false, true) => (self.index + count - 1) % count,
        };
        let Hit { node, start, end } = hits[self.index];
        if window.evaluate(&format!("{FIND}({node},{start},true,{end})"))? != true {
            return Ok((0, 0));
        }
        Ok((self.index as u32 + 1, count as u32))
    }
}

#[test]
fn find_offsets_count_dom_units_after_case_changes() {
    let mut hits = Vec::new();
    matches(&mut hits, "café", 7, 0, "🍐İCAFÉ, Café");
    assert_eq!(
        hits,
        [
            Hit {
                node: 7,
                start: 3,
                end: 7
            },
            Hit {
                node: 7,
                start: 9,
                end: 13
            },
        ]
    );
}
