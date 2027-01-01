use super::*;
use adblock::{
    content_blocking::{CbRuleEquivalent, CbType},
    filters::network::{FilterPart, NetworkFilter, NetworkFilterMask as Mask},
    lists::parse_filters,
};
use files::{check_limits, push};
use input::{Rule, scan};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MAX_LISTS: usize = 32;
const MAX_ENTRIES: usize = 40_000;
// ABP separators exclude letters, digits, underscore, dot, percent and dash.
// WebKit's URL filters do not support alternation.
const SEPARATOR: &str = "[^a-zA-Z0-9_.%-]";

fn built_in(name: &str) -> bool {
    matches!(
        name,
        "noop.js"
            | "noopjs"
            | "abp-resource:blank-js"
            | "noop.txt"
            | "nooptext"
            | "noop.html"
            | "noopframe"
            | "noop.css"
            | "empty"
            | "1x1.gif"
            | "1x1-transparent.gif"
    )
}

// Keep the blocking part of $redirect when a platform cannot serve the
// replacement. Never turn a conditional redirect or its exception into a block.
pub(super) fn redirect(out: &mut String, line: &str, ladybird: bool) {
    let Some((pattern, options)) = line.rsplit_once('$') else {
        return;
    };
    let mut keep = Vec::new();
    let mut block = false;
    for option in options.split(',') {
        if let Some(value) = option
            .strip_prefix("redirect=")
            .or_else(|| option.strip_prefix("redirect-rule="))
        {
            let name = value
                .rsplit_once(':')
                .filter(|(_, n)| n.parse::<i32>().is_ok())
                .map_or(value, |(name, _)| name);
            if ladybird && built_in(name) {
                return push(out, line);
            }
            block = option.starts_with("redirect=");
        } else {
            keep.push(option);
        }
    }
    if block && !pattern.starts_with("@@") {
        out.push_str(pattern);
        if !keep.is_empty() {
            out.push('$');
            out.push_str(&keep.join(","));
        }
        out.push('\n');
    }
}

/// Plain text for Ladybird's own adblock engine, with its six built-in
/// replacements. Empty output means there is no usable list.
pub fn ladybird_text(target: Target, sources: &[Source<'_>]) -> String {
    std::panic::catch_unwind(|| {
        let mut out = String::new();
        if check_limits(sources).is_err() {
            return out;
        }
        for source in sources {
            let Ok(text) = conditions::resolve(source, target) else {
                return String::new();
            };
            scan(&text, source.trust, |line, rule| match rule {
                Rule::Network { redirect: true, .. } => redirect(&mut out, line, true),
                Rule::Network { .. } | Rule::Cosmetic { plain: true } => push(&mut out, line),
                _ => {}
            });
        }
        out
    })
    .unwrap_or_default()
}

/// Only ordinary stream rules may be combined with sources for disk storage.
/// For isolated or protected Spaces pass empty sources and the Space's own
/// overlay rules. Keep the result in memory. An empty result is valid when
/// there are no convertible blocks. Each id is the SHA-256 of the UTF-8 JSON.
/// Repeat exceptions after ordinary blocks and before important blocks in
/// every list of at most 40,000 entries. Apply the owner layer last.
/// Omit method and document-only rules that would broaden during conversion.
pub fn webkit_lists(
    target: Target,
    sources: &[Source<'_>],
    rules: &str,
) -> Result<Vec<WebKitList>, CompileError> {
    std::panic::catch_unwind(|| {
        if rules.len() > 48 * 1024 || rules.lines().any(|l| l.len() > 4096) {
            return Err(CompileError::TooLarge(48 * 1024));
        }
        let owner = Source {
            id: "owner",
            text: rules,
            trust: Trust::Standard,
            stop: false,
        };
        Layer::new(target, sources)?.split(Layer::new(target, &[owner])?)
    })
    .unwrap_or(Err(CompileError::Conversion))
}

// WebKit added ping in 6993628f72bf (2019), then fetch, websocket and
// other in 776fdecf4fdc (2021). All four are accepted at our macOS 14 and
// iOS 17 minima. See WebKit-7616.1.27.10.11, ResourceLoadInfo.cpp:107-122.
// "other" also includes worker imports, icons, manifests and CSP reports.
// Only extend explicit ping rules to sendBeacon when a host or path limits
// the effect. In particular, never widen EasyPrivacy's *$ping,third-party.
fn scoped_ping(filter: &NetworkFilter<'_>) -> bool {
    if !filter.mask.contains(Mask::FROM_PING) || filter.mask.contains(Mask::FROM_OTHER) {
        return false;
    }
    let Some((_, options)) = filter
        .raw_line
        .as_deref()
        .and_then(|line| line.rsplit_once('$'))
    else {
        return false;
    };
    options.split(',').any(|o| matches!(o, "ping" | "beacon"))
        && !options.split(',').any(|o| o == "~other")
        && (filter.hostname.as_deref().is_some_and(|s| !s.is_empty())
            || matches!(&filter.filter, FilterPart::Simple(s) if s.bytes().any(|b| b.is_ascii_alphanumeric())))
}

fn restore_types(types: &mut Vec<Value>, mask: Mask, beacon: bool) {
    // The converter's raw token covers fetch, sockets, pings and other.
    // Replace it only in the non-document part of a split rule.
    if types.iter().any(|t| t == "raw") {
        types.retain(|t| t != "raw");
        for (flag, name) in [
            (Mask::FROM_XMLHTTPREQUEST, "fetch"),
            (Mask::FROM_PING, "ping"),
            (Mask::FROM_OTHER, "other"),
            (Mask::FROM_WEBSOCKET, "websocket"),
        ] {
            if mask.contains(flag) || (name == "other" && beacon) {
                types.push(name.into());
            }
        }
    }
    types.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
}

#[derive(Default)]
struct Layer {
    blocks: Vec<String>,
    exceptions: Vec<String>,
    important: Vec<String>,
}

impl Layer {
    fn new(target: Target, sources: &[Source<'_>]) -> Result<Self, CompileError> {
        check_limits(sources)?;
        let mut network = String::new();
        for source in sources {
            scan(
                &conditions::resolve(source, target)?,
                source.trust,
                |line, rule| {
                    if let Rule::Network {
                        webkit: true,
                        redirect: replace,
                        ..
                    } = rule
                    {
                        if replace {
                            redirect(&mut network, line, false);
                        } else {
                            push(&mut network, line);
                        }
                    }
                },
            );
            if network.len() > input::TOTAL * 2 {
                return Err(CompileError::TooLarge(input::TOTAL * 2));
            }
        }
        Self::parse(&network)
    }

    fn parse(network: &str) -> Result<Self, CompileError> {
        // FilterSet::into_content_blocking loses the important bit. Use
        // the same per-filter converter, retaining priority until splitting.
        let (filters, _) = parse_filters(network.lines(), true, Default::default());
        let disabled: std::collections::HashSet<_> = filters
            .iter()
            .filter(|f| f.is_badfilter())
            .map(|f| f.get_id())
            .collect();
        let mut layer = Self::default();
        for mut filter in filters {
            if filter.is_badfilter() || disabled.contains(&filter.get_id()) {
                continue;
            }
            let important = filter.mask.contains(Mask::IS_IMPORTANT);
            // adblock 0.14 folds ||host^ into an empty pattern with a
            // hostname. Its converter drops that boundary and any final ^
            // in a path, and treats internal separators as literal carets.
            let host_boundary = filter.hostname.is_some()
                && matches!(filter.filter, FilterPart::Empty)
                && filter
                    .raw_line
                    .as_deref()
                    .is_some_and(|s| s.split('$').next().is_some_and(|p| p.ends_with('^')));
            let trailing = matches!(&filter.filter, FilterPart::Simple(s) if s.ends_with('^'));
            let anchored = filter.mask.contains(Mask::IS_RIGHT_ANCHOR);
            // Keep a raw placeholder for resource types missing from adblock
            // 0.14's enum. Never let the placeholder turn $~xhr into all types.
            let mask = filter.mask;
            let beacon = scoped_ping(&filter);
            if !mask.contains(Mask::FROM_NETWORK_TYPES)
                && mask.intersects(Mask::FROM_PING | Mask::FROM_OTHER | Mask::FROM_WEBSOCKET)
            {
                filter.mask.insert(Mask::FROM_XMLHTTPREQUEST);
                filter.mask.remove(Mask::FROM_OTHER);
            }
            let Ok(converted) = CbRuleEquivalent::try_from(filter) else {
                continue;
            };
            for mut rule in converted {
                let group = match rule.action.typ {
                    CbType::Block if important => &mut layer.important,
                    CbType::Block => &mut layer.blocks,
                    CbType::IgnorePreviousRules => &mut layer.exceptions,
                    _ => continue,
                };
                let url = &mut rule.trigger.url_filter;
                if url.contains(r"\^") {
                    *url = url.replace(r"\^", SEPARATOR);
                }
                if url == "^https?://" && mask.contains(Mask::FROM_WEBSOCKET) {
                    // A patternless rule (e.g. $websocket,domain=...) also
                    // applies to ws(s). Leave scheme-specific rules alone.
                    *url = ".*".into();
                }
                // A serialized HTTP(S) or WS(S) URL always has a slash or
                // port after the host. A path may also end at the separator.
                let end = if trailing {
                    if anchored {
                        url.pop(); // Restore the explicit | after the separator.
                    }
                    Some(format!("{url}$"))
                } else {
                    None
                };
                if host_boundary || trailing {
                    url.push_str(SEPARATOR);
                    if trailing && anchored {
                        url.push('$');
                    }
                }
                let mut value = serde_json::to_value(rule).map_err(|_| CompileError::Conversion)?;
                if let Some(Value::Array(types)) = value["trigger"].get_mut("resource-type") {
                    restore_types(types, mask, beacon);
                }
                group.push(serde_json::to_string(&value).map_err(|_| CompileError::Conversion)?);
                if let Some(end) = end {
                    value["trigger"]["url-filter"] = Value::String(end);
                    group
                        .push(serde_json::to_string(&value).map_err(|_| CompileError::Conversion)?);
                }
            }
        }
        Ok(layer)
    }

    fn split(self, owner: Self) -> Result<Vec<WebKitList>, CompileError> {
        if self.blocks.is_empty()
            && self.important.is_empty()
            && owner.blocks.is_empty()
            && owner.important.is_empty()
        {
            return Ok(Vec::new());
        }
        // WebKit's ignore-previous-rules clears only earlier actions in
        // this list. The final top-frame exception must override both layers.
        let mut tail = owner.blocks;
        tail.extend(owner.exceptions);
        tail.extend(owner.important);
        tail.push(json!({
            "trigger":{"url-filter":".*", "resource-type":["document"],"load-context":["top-frame"]},
            "action":{"type":"ignore-previous-rules"}
        }).to_string());
        let capacity = MAX_ENTRIES.saturating_sub(self.exceptions.len() + tail.len());
        let repeat = capacity.saturating_sub(self.important.len());
        let mut result: Vec<WebKitList> = Vec::new();
        let mut total = 0;
        let mut emit = |ordinary: &[String], important: &[String]| {
            let entries: Vec<_> = ordinary
                .iter()
                .chain(&self.exceptions)
                .chain(important)
                .chain(&tail)
                .map(String::as_str)
                .collect();
            if entries.len() > MAX_ENTRIES || result.len() == MAX_LISTS {
                return Err(CompileError::Conversion);
            }
            total += entries.iter().map(|s| s.len() + 1).sum::<usize>() + 1;
            if total > 256 * 1024 * 1024 {
                return Err(CompileError::TooLarge(256 * 1024 * 1024));
            }
            let json = format!("[{}]", entries.join(","));
            let id = format!("{:x}", Sha256::digest(json.as_bytes()));
            if !result.iter().any(|list| list.id == id) {
                result.push(WebKitList { id, json });
            }
            Ok(())
        };
        if self.blocks.is_empty() && self.important.len() <= capacity {
            emit(&[], &self.important)?;
        } else if repeat > 0 && self.blocks.len().div_ceil(repeat) <= MAX_LISTS {
            for chunk in self.blocks.chunks(repeat) {
                emit(chunk, &self.important)?;
            }
        } else {
            // A large important-only list may itself span several chunks.
            // A block in any list wins. Exceptions remain local to each.
            if capacity == 0 {
                return Err(CompileError::Conversion);
            }
            for chunk in self.blocks.chunks(capacity) {
                emit(chunk, &[])?;
            }
            for chunk in self.important.chunks(capacity) {
                emit(&[], chunk)?;
            }
        }
        Ok(result)
    }
}
