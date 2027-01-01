use super::*;
use adblock::{cosmetic_filter_cache::ProceduralOrActionFilter, request::Request};
use input::safe_css;
use std::collections::{BTreeSet, HashSet};

fn append_script(out: &mut String, script: &str) {
    if !script.is_empty() {
        out.push_str("(()=>{\nconst scriptletGlobals = {};\n");
        out.push_str(script);
        out.push_str("\n})();\n");
    }
}

impl Policy {
    /// Build a frame's styles, vetted procedural data, pinned scripts and CSP.
    /// The top-level switch governs subframes too.
    pub fn document(&self, url: &str, top: &str) -> Document {
        let mut doc = Document::default();
        if !self.active(top) || mellow_address::parse_web(url).is_none() {
            return doc;
        }
        let mut styles = BTreeSet::new();
        let mut exceptions = HashSet::new();
        let mut procedural = BTreeSet::new();
        let mut csp = Vec::new();
        let request = matches!(self.base.target.flavor, Flavor::Gecko | Flavor::Ladybird)
            .then(|| {
                Request::new(
                    url,
                    top,
                    if url == top { "document" } else { "sub_frame" },
                    "GET",
                )
                .ok()
            })
            .flatten();
        doc.generic = true;
        for engine in [&self.base.engines.main, &self.owner.main] {
            let frame = library::cosmetics(false, || engine.url_cosmetic_resources(url));
            let isolated =
                library::cosmetics(true, || engine.url_cosmetic_resources(url).injected_script);
            append_script(&mut doc.scriptlets, &frame.injected_script);
            append_script(&mut doc.isolated_scriptlets, &isolated);
            doc.generic &= !frame.generichide;
            exceptions.extend(frame.exceptions);
            styles.extend(
                frame
                    .hide_selectors
                    .into_iter()
                    .map(|s| (s, "display:none!important".to_owned())),
            );
            for json in frame.procedural_actions {
                let Ok(rule) = serde_json::from_str::<ProceduralOrActionFilter>(&json) else {
                    continue;
                };
                if let Some(css) = rule.as_css() {
                    styles.insert(css);
                } else {
                    procedural.insert(json);
                }
            }
            if let Some(policy) = request.as_ref().and_then(|r| engine.get_csp_directives(r)) {
                csp.push(policy);
            }
        }
        for (selector, style) in styles {
            if !exceptions.contains(&selector) && safe_css(&selector) && safe_css(&style) {
                doc.css.push_str(&selector);
                doc.css.push('{');
                doc.css.push_str(&style);
                doc.css.push_str("}\n");
            }
        }
        doc.procedural = procedural.into_iter().collect();
        doc.exceptions = exceptions.into_iter().collect();
        doc.exceptions.sort_unstable();
        doc.csp = (!csp.is_empty()).then(|| csp.join(","));
        doc
    }

    /// Resolve generic selectors for observed names, respecting document exceptions.
    pub fn selectors(&self, document: &Document, classes: &[&str], ids: &[&str]) -> Vec<String> {
        if !document.generic {
            return Vec::new();
        }
        let exceptions = document.exceptions.iter().cloned().collect();
        let mut result = Vec::new();
        for engine in [&self.base.engines.main, &self.owner.main] {
            result.extend(engine.hidden_class_id_selectors(classes, ids, &exceptions));
        }
        result.retain(|s| safe_css(s));
        result.sort_unstable();
        result.dedup();
        result
    }
}

fn guard(url: &str, code: String) -> String {
    if code.is_empty() {
        return code;
    }
    let Some(mut url) = mellow_address::parse_web(url) else {
        return String::new();
    };
    url.set_fragment(None);
    let Ok(href) = serde_json::to_string(url.as_str()) else {
        return String::new();
    };
    format!("(()=>{{if(location.href.split('#',1)[0]!=={href})return;\n{code}\n}})();")
}

/// Bind both worlds to this frame's address, ignoring fragment-only changes.
/// Pass rule data as JSON. The isolated world installs styles at document start.
pub fn page_scripts(url: &str, document: &Document) -> PageScripts {
    let mut isolated = document.isolated_scriptlets.clone();
    if (!document.css.is_empty() || !document.procedural.is_empty())
        && let Ok(css) = serde_json::to_string(&document.css)
        && let Ok(rules) = serde_json::to_string(&document.procedural)
    {
        isolated.push_str(include_str!("cosmetic.js"));
        isolated.push_str(&format!("({css},{rules});"));
    }
    PageScripts {
        main: guard(url, document.scriptlets.clone()),
        isolated: guard(url, isolated),
    }
}
