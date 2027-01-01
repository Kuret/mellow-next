use super::*;
use adblock::{FilterSet, content_blocking::CbType};
use files::{check_limits, push};
use input::{Rule, scan};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MAX_LISTS: usize = 32;
const MAX_ENTRIES: usize = 40_000;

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
            scan(
                &preprocess(source.text, target),
                source.trust,
                |line, rule| match rule {
                    Rule::Network { redirect: true, .. } => redirect(&mut out, line, true),
                    Rule::Network { .. } | Rule::Cosmetic { plain: true } => push(&mut out, line),
                    _ => {}
                },
            );
        }
        out
    })
    .unwrap_or_default()
}

/// Only ordinary stream rules may be combined with sources for disk storage.
/// For isolated or protected Spaces pass empty sources and the Space's own
/// overlay rules. Keep the result in memory. An empty result is valid when
/// there are no convertible blocks. Each id is the SHA-256 of the UTF-8 JSON.
/// Repeat all exceptions after blocks in every list of at most 40,000 entries.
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
        let mut all = sources.to_vec();
        all.push(Source {
            id: "owner",
            text: rules,
            trust: Trust::Standard,
            stop: false,
        });
        check_limits(&all)?;
        let mut filters = FilterSet::new(true);
        for source in all {
            let mut network = String::new();
            scan(
                &preprocess(source.text, target),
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
            filters.add_filter_list(network, Default::default());
        }
        convert(filters)
    })
    .unwrap_or(Err(CompileError::Conversion))
}

fn convert(filters: FilterSet) -> Result<Vec<WebKitList>, CompileError> {
    let (converted, _) = filters
        .into_content_blocking()
        .map_err(|_| CompileError::Conversion)?;
    let mut blocks = Vec::new();
    let mut exceptions = Vec::new();
    for rule in converted {
        let group = match rule.action.typ {
            CbType::Block => &mut blocks,
            CbType::IgnorePreviousRules => &mut exceptions,
            _ => continue,
        };
        let mut value = serde_json::to_value(rule).map_err(|_| CompileError::Conversion)?;
        // The converter uses a HashSet. Keep identifiers stable across builds.
        if let Some(Value::Array(types)) = value["trigger"].get_mut("resource-type") {
            types.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        group.push(serde_json::to_string(&value).map_err(|_| CompileError::Conversion)?);
    }
    if blocks.is_empty() {
        return Ok(vec![]);
    }
    exceptions.push(json!({
        "trigger":{"url-filter":".*", "resource-type":["document"],"load-context":["top-frame"]},
        "action":{"type":"ignore-previous-rules"}
    }).to_string());
    let size = MAX_ENTRIES.saturating_sub(exceptions.len());
    if size == 0 || blocks.len().div_ceil(size) > MAX_LISTS {
        return Err(CompileError::Conversion);
    }
    let suffix = exceptions.join(",");
    let mut result = Vec::new();
    let mut total = 0;
    for chunk in blocks.chunks(size) {
        total += chunk.iter().map(|s| s.len() + 1).sum::<usize>() + suffix.len() + 2;
        if total > 256 * 1024 * 1024 {
            return Err(CompileError::TooLarge(256 * 1024 * 1024));
        }
        let json = format!("[{},{suffix}]", chunk.join(","));
        let id = format!("{:x}", Sha256::digest(json.as_bytes()));
        result.push(WebKitList { id, json });
    }
    Ok(result)
}
