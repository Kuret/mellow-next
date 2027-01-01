//! The policy API never reads files or fetches URLs. Callers must keep the
//! previous policy until its replacement opens and passes the self-check.
//! WP1 step B supplies the compiler and policy engines.
pub use mellow_address::filtering::{Kind, Overlay, SiteRule};
use std::{collections::BTreeMap, sync::Arc};

/// Engine whose list conditionals and supported features apply.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Flavor {
    Chromium,
    Gecko,
    WebKit,
    Ladybird,
}

/// Android WebView is Chromium with `mobile` set.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Target {
    pub flavor: Flavor,
    pub mobile: bool,
}

/// Standard lists cannot use privileged resources. Only explicit trust grants bit 1.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Trust {
    #[default]
    Standard,
    Trusted,
}

/// `stop` lists may also refuse a main document.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub id: &'a str,
    pub text: &'a str,
    pub trust: Trust,
    pub stop: bool,
}

/// Lines count from 1.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineError {
    pub line: u32,
    pub reason: String,
}

/// Counts for a preview, with at most 200 diagnostics in source order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Summary {
    pub network: u32,
    pub cosmetic: u32,
    pub scriptlets: u32,
    pub needs_trust: u32,
    pub unsupported: u32,
    /// The first 200 at most.
    pub errors: Vec<LineError>,
}

/// A failed compilation must leave the last good rules in use.
#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error("The lists have more than {0} rules.")]
    TooManyRules(usize),
    #[error("The lists are larger than {0} bytes.")]
    TooLarge(usize),
    #[error("The lists contain no usable rules.")]
    Empty,
    #[error("WebKit could not use these rules.")]
    Conversion,
    #[error("Filter compilation is not implemented yet.")]
    NotImplemented,
}

/// A helper must refuse navigation when it cannot open a policy.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("The rules file does not match its checksum.")]
    Checksum,
    #[error("The rules file has another format version.")]
    Version,
    #[error("The rules file is damaged.")]
    Damaged,
    #[error("The scriptlet library is not the one shipped with this build.")]
    Library,
    #[error("The custom rules are too large.")]
    Overlay,
    #[error("Loading a filter policy is not implemented yet.")]
    NotImplemented,
}

/// Immutable base file, digest of its exact bytes and counts keyed by source id.
pub struct Compiled {
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
    pub lists: BTreeMap<String, Summary>,
}

/// One WebKit content rule list. The id includes a digest of the JSON.
pub struct WebKitList {
    pub id: String,
    pub json: String,
}

/// Count usable rules without executing list content. Report unsafe CSS, CSP reporting
/// directives and unsupported actions, even for trusted sources.
pub fn inspect(text: &str, trust: Trust) -> Summary {
    let _ = trust;
    Summary {
        unsupported: text.lines().count().min(u32::MAX as usize) as u32,
        errors: vec![LineError {
            line: 1,
            reason: CompileError::NotImplemented.to_string(),
        }],
        ..Summary::default()
    }
}

/// An empty result has no usable rules and must fail list acceptance.
/// Evaluates `!#if`. The fetcher has already resolved `!#include`.
pub fn preprocess(text: &str, target: Target) -> String {
    let _ = target;
    if text.lines().any(|line| line.trim_start().starts_with("!#")) {
        String::new()
    } else {
        text.to_owned()
    }
}

/// Build the base, stop and rewrite-exception engines. Limit inputs to 16 MiB per list,
/// 64 MiB total and 500,000 rules. Never accept executable code from lists.
pub fn compile(target: Target, sources: &[Source<'_>]) -> Result<Compiled, CompileError> {
    let _ = (target, sources);
    Err(CompileError::NotImplemented)
}

/// `rules` holds the owner's own rules. Their exceptions go into every list.
/// Limit each JSON list to 40,000 entries including repeated exceptions. Omit method
/// and document-only rules that would broaden during conversion.
pub fn webkit_lists(
    target: Target,
    sources: &[Source<'_>],
    rules: &str,
) -> Result<Vec<WebKitList>, CompileError> {
    let _ = (target, sources, rules);
    Err(CompileError::NotImplemented)
}

/// Plain text with only the rules Ladybird can use. An empty result means
/// there is no usable list and the caller must keep the last good one.
pub fn ladybird_text(target: Target, sources: &[Source<'_>]) -> String {
    let _ = (target, sources);
    String::new()
}

/// Compiled lists: the main engine, the stop engine and the exceptions to
/// `removeparam`. Private fields hold the three engines.
pub struct Base {
    _private: (),
}

impl Base {
    /// Check the digest and format before deserialization.
    /// The bytes must never change while the value is alive.
    pub fn open<T>(bytes: T, sha256: [u8; 32]) -> Result<Arc<Self>, OpenError>
    where
        T: AsRef<[u8]> + Send + Sync + 'static,
    {
        let _ = (bytes, sha256);
        Err(OpenError::NotImplemented)
    }
}

/// uBlock Origin's scriptlets and replacement files, from library.json.
pub struct Library {
    _private: (),
}

impl Library {
    /// Refuses every file except the one pinned when this crate was built.
    pub fn open(bytes: &[u8]) -> Result<Arc<Self>, OpenError> {
        // No library is pinned until WP2 supplies the artifact.
        let _ = bytes;
        Err(OpenError::Library)
    }
}

/// One request in a document pinned to this policy, including its HTTP method.
#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub url: &'a str,
    /// The document that asks. Empty if unknown.
    pub source: &'a str,
    /// The top-level page. It decides whether the site is off.
    pub top: &'a str,
    pub kind: Kind,
    pub method: &'a str,
}

/// A single request decision. Only the shipped library can supply a replacement body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    Allow,
    Block,
    /// A malicious main document.
    Stop,
    Rewrite(String),
    Replace {
        mime: String,
        body: Vec<u8>,
    },
}

/// Cosmetic rules and response policy for one frame under its top-level site.
#[derive(Clone, Debug, Default)]
pub struct Document {
    pub css: String,
    /// JSON for the shipped procedural runner.
    pub procedural: Vec<String>,
    pub scriptlets: String,
    /// Ask `selectors` about class names and ids.
    pub generic: bool,
    pub csp: Option<String>,
    pub exceptions: Vec<String>,
}

/// Origin-checked scriptlets for the main world and cosmetic code for the isolated world.
pub struct PageScripts {
    /// For the page's own world.
    pub main: String,
    pub isolated: String,
}

/// Immutable snapshot retained for the whole document, including redirects and frames.
pub struct Policy {
    _private: (),
}

impl Policy {
    /// Attach a bounded, in-memory overlay to the verified base and library.
    pub fn new(
        base: Arc<Base>,
        library: Arc<Library>,
        overlay: &Overlay,
    ) -> Result<Arc<Self>, OpenError> {
        let _ = (base, library, overlay);
        Err(OpenError::NotImplemented)
    }

    /// Before Prepare, prove a block, an allow and a cosmetic match in memory.
    pub fn self_check(&self) -> bool {
        false
    }

    /// Use the most specific top-level site rule, falling back to the overlay switch.
    pub fn active(&self, top: &str) -> bool {
        let _ = top;
        true
    }

    /// Allow disabled sites first. Only the stop engine can refuse a main document.
    /// For subresources apply the base then owner overrides, then any rewrite
    /// unless an exception to removeparam matches.
    pub fn check(&self, query: &Query<'_>) -> Verdict {
        if query.kind == Kind::Document {
            Verdict::Stop
        } else {
            Verdict::Block
        }
    }

    /// Only emit safe cosmetic rules and pinned scriptlets allowed by source trust.
    pub fn document(&self, url: &str, top: &str) -> Document {
        let _ = (url, top);
        Document::default()
    }

    /// Resolve generic selectors for observed names, respecting document exceptions.
    pub fn selectors(&self, document: &Document, classes: &[&str], ids: &[&str]) -> Vec<String> {
        let _ = (document, classes, ids);
        Vec::new()
    }
}

/// The scripts check the address again before they do anything.
pub fn page_scripts(url: &str, document: &Document) -> PageScripts {
    let _ = (url, document);
    PageScripts {
        main: String::new(),
        isolated: String::new(),
    }
}
