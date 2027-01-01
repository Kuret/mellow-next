//! What a control is, read from the browser instead of from the page.
//!
//! Ladybird runs every script of an automation client in the page's own
//! world. A page can change what such a script sees and says. So a click of
//! a linked comparison never rests on one. The browser itself lists the
//! nodes of a document, and a search for `:hover` shows what its own hit
//! test found under the pointer. This is the same description as target.js
//! makes, for the controls that markup alone can name.
use mellow_surface::compare::{Context, Target, WORDS as LISTS, fingerprint};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::LazyLock,
};
use unicode_normalization::UnicodeNormalization;
use url::Url;

const LIMIT: usize = 60_000;

#[derive(Debug, Default)]
pub struct Node {
    /// Empty for text and shadow roots.
    local: String,
    attributes: BTreeMap<String, String>,
    text: String,
    parent: Option<usize>,
    children: Vec<usize>,
    shadow: Option<usize>,
    pub shared: String,
    pub closed: bool,
}

/// What only the page can say: the values of fields that hold nothing
/// private, and the size of frames. A page that lies about its own fields
/// keeps itself out of the comparison.
#[derive(Debug, Default)]
pub struct Live {
    pub checked: HashSet<String>,
    pub values: BTreeMap<String, Option<String>>,
    pub sizes: BTreeMap<String, (f64, f64)>,
    /// Of the document's own window.
    pub window: (f64, f64),
}

impl Live {
    /// Without an answer it could be there.
    fn shows(&self, shared: &str) -> bool {
        self.sizes
            .get(shared)
            .is_none_or(|(width, height)| *width > 0. && *height > 0.)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    Size,
    Value,
    /// Only if it is still what the page itself put there.
    Written,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Risk {
    Asks,
    Field,
    Foreign,
}

#[derive(Debug, Default)]
struct Content {
    words: String,
    pictures: Vec<String>,
    pending: bool,
    values: Vec<String>,
    amount: usize,
    /// Set if there was too much to read. It is equal to nothing then.
    unlike: String,
    /// Without how anything in it stands.
    plainly: bool,
}

impl Content {
    fn say(&mut self, text: &str, counts: bool) {
        self.words.push_str(text);
        if counts {
            self.amount += letters(text);
        }
    }

    fn line(&self) -> String {
        let words = self.words.split_whitespace().collect::<Vec<_>>();
        words.join(" ").to_lowercase()
    }

    fn size(&self) -> usize {
        self.line().encode_utf16().count()
    }

    /// Text, pictures and values.
    fn sums(&self) -> ([u32; 2], [u32; 2], [u32; 2]) {
        let sum = |text: &str| fingerprint(if text.is_empty() { " " } else { text });
        if !self.unlike.is_empty() {
            return (sum(&self.unlike), [0; 2], sum(&self.unlike));
        }
        (
            sum(&self.line()),
            if self.pending {
                [0; 2]
            } else {
                sum(&self.pictures.join(" "))
            },
            sum(&self.values.join("\n")),
        )
    }
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

fn number(text: &str) -> bool {
    (1..=12).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, Default)]
pub struct Tree {
    nodes: Vec<Node>,
}

const FIELDS: &[&str] = &["textbox", "combobox", "searchbox", "spinbutton"];
const ROLES: &[&str] = &[
    "button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "option", "slider",
];
/// The same words as target.js knows, from the same file.
static WORDS: LazyLock<HashMap<String, Vec<String>>> = LazyLock::new(|| {
    let lists: HashMap<String, Vec<String>> = serde_json::from_str(LISTS).unwrap();
    lists
        .into_iter()
        .map(|(name, lines)| (name, lines.join("|").split('|').map(fold).collect()))
        .collect()
});

fn list(name: &str) -> &'static [String] {
    &WORDS[name]
}

fn listed(name: &str, word: &str) -> bool {
    list(name).iter().any(|item| item == word)
}

/// "utm_*" stands for everything that starts with it.
fn fits(name: &str, value: &str) -> bool {
    list(name).iter().any(|item| {
        if let Some(start) = item.strip_suffix('*') {
            value.starts_with(start)
        } else if let Some(end) = item.strip_prefix('*') {
            value.ends_with(end)
        } else {
            value == item
        }
    })
}

/// Any of these words or phrases is in the text. "=ok" has to be all of it.
fn says(names: &[&str], text: &str) -> bool {
    let line = words_in(text, 4000).join(" ");
    let around = format!(" {line} ");
    names.iter().flat_map(|name| list(name)).any(|item| {
        if let Some(all) = item.strip_prefix('=') {
            line == all
        } else if item.chars().all(|c| c.is_ascii_lowercase() || c == ' ') {
            around.contains(&format!(" {item} "))
        } else {
            line.contains(item)
        }
    })
}

fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .nfc()
        .flat_map(|c| {
            match c {
                'ł' | 'Ł' => "l",
                'ø' | 'Ø' => "o",
                'ı' => "i",
                'ß' => "ss",
                'æ' | 'Æ' => "ae",
                'đ' | 'Đ' => "d",
                _ => return vec![c],
            }
            .chars()
            .collect()
        })
        .collect()
}

fn plain(text: &str) -> String {
    fold(&cut(text, 200))
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// "txtPass", "user-pass" and "Pass 2" all hold the word "pass".
fn words(text: &str) -> Vec<String> {
    words_in(text, 200)
}

fn words_in(text: &str, limit: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut small = false;
    for c in fold(&cut(text, limit)).chars() {
        if !c.is_alphabetic() || small && c.is_uppercase() {
            all.push(String::new());
        }
        if c.is_alphabetic() {
            all.last_mut().unwrap().extend(c.to_lowercase());
        }
        small = c.is_lowercase();
    }
    all.retain(|word| !word.is_empty());
    all
}

fn sensitive(name: &str) -> bool {
    let squeezed = plain(name);
    if list("private_parts")
        .iter()
        .any(|part| squeezed.contains(part))
    {
        return true;
    }
    let words = words(name);
    const INNOCENT: &[&str] = &[
        "compass",
        "bypass",
        "trespass",
        "overpass",
        "underpass",
        "surpass",
    ];
    if words.iter().any(|word| {
        listed("private_words", word)
            || word.ends_with("pass") && !INNOCENT.contains(&word.as_str())
    }) {
        return true;
    }
    if words.iter().any(|word| listed("harmless_codes", word)) {
        return false;
    }
    words.iter().any(|word| {
        list("code_words")
            .iter()
            .find(|end| word.ends_with(*end) || word.strip_suffix('s') == Some(end))
            .is_some_and(|end| {
                let what = &word[..word.rfind(end.as_str()).unwrap()];
                !listed("harmless_codes", what)
            })
    })
}

/// Signing in, paying, ordering or confirming.
const RISKS: &[&str] = &["sign_in", "pay", "order", "confirm"];

/// Nothing but a choice about cookies, such as "Accept all". One other word
/// can make it do something else.
fn choice(text: &str) -> bool {
    if text.chars().any(price) {
        return false;
    }
    let words = words_in(text, 1000);
    words.iter().any(|word| listed("consent_words", word))
        && words
            .iter()
            .all(|word| listed("consent_words", word) || listed("consent_fillers", word))
}

/// A price, or a part of something.
fn price(c: char) -> bool {
    matches!(
        c,
        '$' | '%' | '\u{a2}'..='\u{a5}' | '\u{58f}' | '\u{60b}' | '\u{66a}' | '\u{7fe}' | '\u{7ff}'
            | '\u{9f2}' | '\u{9f3}' | '\u{9fb}' | '\u{af1}' | '\u{bf9}' | '\u{e3f}' | '\u{17db}'
            | '\u{2030}' | '\u{20a0}'..='\u{20cf}' | '\u{a838}' | '\u{fdfc}' | '\u{fe69}' | '\u{fe6a}'
            | '\u{ff04}' | '\u{ff05}' | '\u{ffe0}' | '\u{ffe1}' | '\u{ffe5}' | '\u{ffe6}'
    )
}

/// The windows of the consent platforms and the buttons in them, as the
/// simple selectors that the other engines match.
struct Window {
    boxes: Vec<Simple>,
    buttons: Vec<Simple>,
}

#[derive(Default)]
struct Simple {
    local: Option<String>,
    id: Option<String>,
    class: Option<String>,
    /// A name, what it holds, and if that is only the start.
    attribute: Option<(String, Option<String>, bool)>,
}

impl Simple {
    /// `tag`, `#id`, `.class`, `[name]`, `[name=value]` and `[name^=value]`.
    fn parse(text: &str) -> Self {
        let mut simple = Self::default();
        let (plain, attribute) = text.split_once('[').unwrap_or((text, ""));
        if let Some(inside) = attribute.strip_suffix(']') {
            simple.attribute = Some(match inside.split_once('=') {
                Some((name, value)) => match name.strip_suffix('^') {
                    Some(name) => (name.to_owned(), Some(value.to_owned()), true),
                    None => (name.to_owned(), Some(value.to_owned()), false),
                },
                None => (inside.to_owned(), None, false),
            });
        }
        let at = plain.find(['#', '.']).unwrap_or(plain.len());
        let (local, name) = plain.split_at(at);
        simple.local = (!local.is_empty()).then(|| local.to_owned());
        simple.id = name.strip_prefix('#').map(str::to_owned);
        simple.class = name.strip_prefix('.').map(str::to_owned);
        simple
    }
}

fn windows(name: &str) -> Vec<Window> {
    let lists: HashMap<String, Vec<String>> = serde_json::from_str(LISTS).unwrap();
    let all = |side: &str| side.split(',').map(Simple::parse).collect();
    lists[name]
        .iter()
        .map(|line| line.split_once(" => ").unwrap())
        .map(|(boxes, buttons)| Window {
            boxes: all(boxes),
            buttons: all(buttons),
        })
        .collect()
}

static PLATFORMS: LazyLock<Vec<Window>> = LazyLock::new(|| windows("consent_platforms"));
static MESSAGES: LazyLock<Vec<Window>> = LazyLock::new(|| windows("consent_messages"));

fn cut(text: &str, units: usize) -> String {
    let mut left = units;
    text.chars()
        .take_while(|c| {
            let fits = left >= c.len_utf16();
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect()
}

fn tidy(text: &str) -> String {
    let text = cut(text, 400);
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cut(&words.to_lowercase(), 200)
}

fn hint(text: &str) -> [u32; 2] {
    if text.is_empty() {
        [0; 2]
    } else {
        fingerprint(text)
    }
}

impl Tree {
    /// From `browsingContext.locateNodes` for the root of a document, with
    /// every level below it.
    pub fn parse(root: &Value) -> Self {
        let mut tree = Self::default();
        tree.add(root, None);
        tree
    }

    fn add(&mut self, source: &Value, parent: Option<usize>) -> Option<usize> {
        if self.nodes.len() >= LIMIT {
            return None;
        }
        let value = &source["value"];
        let i = self.nodes.len();
        self.nodes.push(Node {
            local: value["localName"].as_str().unwrap_or_default().to_owned(),
            attributes: value["attributes"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(name, text)| Some((name.clone(), text.as_str()?.to_owned())))
                .collect(),
            text: if value["nodeType"] == 3 {
                value["nodeValue"].as_str().unwrap_or_default().to_owned()
            } else {
                String::new()
            },
            shared: source["sharedId"].as_str().unwrap_or_default().to_owned(),
            closed: value["mode"] == "closed",
            parent,
            ..Node::default()
        });
        for child in value["children"].as_array().into_iter().flatten() {
            if let Some(child) = self.add(child, Some(i)) {
                self.nodes[i].children.push(child);
            }
        }
        if value["shadowRoot"].is_object() {
            self.nodes[i].shadow = self.add(&value["shadowRoot"], Some(i));
        }
        Some(i)
    }

    pub fn find(&self, shared: &str) -> Option<usize> {
        self.nodes.iter().position(|node| node.shared == shared)
    }

    /// Another number for every document. The browser never gives the same
    /// name to two nodes.
    pub fn mark(&self) -> [u32; 2] {
        fingerprint(self.nodes.first().map_or("", |root| &root.shared))
    }

    pub fn shared(&self, i: usize) -> &str {
        &self.nodes[i].shared
    }

    /// The open shadow root below this element.
    pub fn shadow(&self, i: usize) -> Option<usize> {
        self.nodes[i]
            .shadow
            .filter(|&root| !self.nodes[root].closed)
    }

    fn element(&self, i: usize) -> bool {
        !self.nodes[i].local.is_empty()
    }

    fn attr(&self, i: usize, name: &str) -> Option<&str> {
        self.nodes[i].attributes.get(name).map(String::as_str)
    }

    fn id(&self, i: usize) -> &str {
        self.attr(i, "id").unwrap_or_default()
    }

    /// The element around this one, out through a shadow root.
    fn up(&self, i: usize) -> Option<usize> {
        let mut at = self.nodes[i].parent?;
        while !self.element(at) {
            at = self.nodes[at].parent?;
        }
        Some(at)
    }

    fn chain(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(i), |&at| self.up(at))
    }

    pub fn within(&self, outer: usize, i: usize) -> bool {
        self.chain(i).any(|at| at == outer)
    }

    fn words(&self, i: usize, out: &mut String) {
        out.push_str(&self.nodes[i].text);
        for &child in &self.nodes[i].children {
            self.words(child, out);
        }
    }

    fn text(&self, i: usize) -> String {
        let mut out = String::new();
        self.words(i, &mut out);
        out
    }

    fn below(&self, i: usize) -> Vec<usize> {
        let mut found = Vec::new();
        let mut queue = self.nodes[i].children.clone();
        while let Some(at) = queue.pop() {
            found.push(at);
            queue.extend(&self.nodes[at].children);
        }
        found
    }

    fn role(&self, i: usize, roles: &[&str]) -> bool {
        self.attr(i, "role")
            .is_some_and(|role| roles.contains(&role))
    }

    fn kind(&self, i: usize) -> String {
        let local = &self.nodes[i].local;
        let mut kind = local.clone();
        if local == "input" {
            let raw = self.attr(i, "type").unwrap_or_default().to_lowercase();
            const KNOWN: &[&str] = &[
                "hidden",
                "text",
                "search",
                "tel",
                "url",
                "email",
                "password",
                "date",
                "month",
                "week",
                "time",
                "datetime-local",
                "number",
                "range",
                "color",
                "checkbox",
                "radio",
                "file",
                "submit",
                "image",
                "reset",
                "button",
            ];
            kind.push(':');
            kind.push_str(if KNOWN.contains(&raw.as_str()) {
                &raw
            } else {
                "text"
            });
        }
        if self.editing(i) {
            kind.push_str(":edit");
        }
        kind
    }

    fn editing(&self, i: usize) -> bool {
        self.chain(i)
            .find_map(|at| self.attr(at, "contenteditable"))
            .is_some_and(|value| value != "false")
    }

    fn field(&self, i: usize) -> bool {
        matches!(
            self.nodes[i].local.as_str(),
            "input" | "textarea" | "select"
        ) || self
            .attr(i, "contenteditable")
            .is_some_and(|value| value != "false")
            || self.role(i, FIELDS)
    }

    fn solid(&self, i: usize) -> bool {
        let local = self.nodes[i].local.as_str();
        matches!(local, "a" | "area") && self.attr(i, "href").is_some()
            || matches!(
                local,
                "button" | "summary" | "label" | "option" | "video" | "audio"
            )
            || self.role(i, ROLES)
            || self.field(i)
    }

    fn loose(&self, i: usize) -> bool {
        self.attr(i, "onclick").is_some()
            || self.attr(i, "tabindex").is_some()
            || self.attr(i, "draggable") == Some("true")
    }

    /// The control around what was hit. None if only its style, which the
    /// page's engine doesn't report here, could say that it is one.
    pub fn control(&self, leaf: usize) -> Option<usize> {
        self.chain(leaf).find(|&i| self.solid(i)).or_else(|| {
            self.chain(leaf)
                .find(|&i| self.loose(i))
                .filter(|&i| !self.below(i).into_iter().any(|at| self.solid(at)))
        })
    }

    /// A click on what was hit is a click on this control. Another one can lie
    /// inside it, with a meaning of its own.
    pub fn owns(&self, i: usize, hit: usize) -> bool {
        self.control(hit)
            .is_some_and(|at| at == i || at == self.switched(i))
    }

    pub fn is_frame(&self, i: usize) -> bool {
        matches!(
            self.nodes[i].local.as_str(),
            "iframe" | "frame" | "embed" | "object"
        )
    }

    fn named(&self, id: &str) -> Option<usize> {
        (0..self.nodes.len()).find(|&i| self.element(i) && self.id(i) == id)
    }

    fn labels(&self, i: usize) -> Vec<usize> {
        let id = self.id(i);
        (0..self.nodes.len())
            .filter(|&at| {
                self.nodes[at].local == "label"
                    && match self.attr(at, "for") {
                        Some(target) => !id.is_empty() && target == id,
                        None => self.within(at, i),
                    }
            })
            .collect()
    }

    /// A label stands for its control.
    fn switched(&self, i: usize) -> usize {
        if self.nodes[i].local != "label" {
            return i;
        }
        match self.attr(i, "for") {
            Some(id) => self.named(id),
            None => {
                let mut inside = self.below(i);
                inside.sort_unstable();
                inside.into_iter().find(|&at| {
                    matches!(
                        self.nodes[at].local.as_str(),
                        "input" | "button" | "select" | "textarea"
                    )
                })
            }
        }
        .unwrap_or(i)
    }

    fn label(&self, i: usize) -> String {
        let said = |name| {
            self.attr(i, name)
                .filter(|text| !text.trim().is_empty())
                .map(tidy)
        };
        if let Some(text) = said("aria-label") {
            return text;
        }
        if let Some(text) = self
            .attr(i, "aria-labelledby")
            .and_then(|ids| self.named(ids.split_whitespace().next()?))
            .map(|at| self.text(at))
            .filter(|text| !text.trim().is_empty())
        {
            return tidy(&text);
        }
        let kind = self.kind(i);
        if let Some(button @ ("button" | "submit" | "reset")) = kind.strip_prefix("input:") {
            return tidy(
                self.attr(i, "value")
                    .filter(|text| !text.is_empty())
                    .unwrap_or(button),
            );
        }
        if kind == "input:image" {
            return tidy(
                ["alt", "title", "value"]
                    .iter()
                    .filter_map(|name| self.attr(i, name))
                    .find(|text| !text.is_empty())
                    .unwrap_or_default(),
            );
        }
        if self.field(i) {
            return tidy(
                &self
                    .attr(i, "placeholder")
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        let label = *self.labels(i).first()?;
                        Some(self.text(label)).filter(|text| !text.is_empty())
                    })
                    .or_else(|| self.attr(i, "title").map(str::to_owned))
                    .unwrap_or_default(),
            );
        }
        let text = self.text(i);
        let text = text.trim();
        if !text.is_empty() {
            return if text.encode_utf16().count() <= 1200 {
                tidy(text)
            } else {
                String::new()
            };
        }
        let inner = |name: &str| {
            let mut below = self.below(i);
            below.sort_unstable();
            below
                .into_iter()
                .find_map(|at| self.attr(at, name))
                .filter(|text| !text.is_empty())
        };
        let drawn = || {
            let mut below = self.below(i);
            below.sort_unstable();
            below
                .into_iter()
                .find(|&at| self.nodes[at].local == "title")
                .map(|at| self.text(at))
        };
        let own = |name| self.attr(i, name).filter(|text| !text.is_empty());
        tidy(
            &own("title")
                .or_else(|| own("alt"))
                .or_else(|| inner("alt"))
                .or_else(|| inner("aria-label"))
                .map(str::to_owned)
                .or_else(drawn)
                .or_else(|| self.icon(i))
                .unwrap_or_default(),
        )
    }

    fn icon(&self, i: usize) -> Option<String> {
        let mut below = self.below(i);
        below.sort_unstable();
        let first = |local: &str, name: &str| {
            let at = below.iter().find(|&&at| self.nodes[at].local == local)?;
            self.attr(*at, name).filter(|text| !text.is_empty())
        };
        first("use", "href")
            .or_else(|| first("path", "d"))
            .map(|drawn| format!("icon {drawn}"))
    }

    fn test(&self, i: usize) -> &str {
        [
            "data-testid",
            "data-test",
            "data-test-id",
            "data-qa",
            "data-cy",
        ]
        .iter()
        .find_map(|name| self.attr(i, name).filter(|text| !text.is_empty()))
        .unwrap_or_default()
    }

    fn base(&self, page: &Url) -> Url {
        (0..self.nodes.len())
            .filter(|&i| self.nodes[i].local == "base")
            .find_map(|i| page.join(self.attr(i, "href")?).ok())
            .unwrap_or_else(|| page.clone())
    }

    fn address(&self, page: &Url, raw: &str) -> String {
        let Ok(url) = self.base(page).join(raw.trim()) else {
            return raw.to_owned();
        };
        let mut query = url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|item| {
                let name = item.split('=').next().unwrap();
                !item.is_empty() && !fits("tracking", name)
            })
            .collect::<Vec<_>>();
        query.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let hash = url.fragment().map(|text| format!("#{text}"));
        format!(
            "{}|{}|{}|{}",
            url.origin().ascii_serialization(),
            url.path(),
            query.join("&"),
            hash.filter(|text| text != "#").unwrap_or_default()
        )
    }

    fn form(&self, i: usize) -> Option<usize> {
        if let Some(id) = self.attr(i, "form") {
            return self.named(id).filter(|&at| self.nodes[at].local == "form");
        }
        self.chain(i).find(|&at| self.nodes[at].local == "form")
    }

    fn submits(&self, i: usize) -> bool {
        match self.kind(i).as_str() {
            "button" => {
                self.form(i).is_some()
                    && !matches!(
                        self.attr(i, "type").map(str::to_lowercase).as_deref(),
                        Some("button" | "reset")
                    )
            }
            "input:submit" | "input:image" => true,
            _ => false,
        }
    }

    fn destination(&self, page: &Url, i: usize) -> String {
        let local = self.nodes[i].local.as_str();
        if matches!(local, "a" | "area")
            && let Some(raw) = self.attr(i, "href")
        {
            let text = raw.trim().to_lowercase();
            return if text.is_empty() || text == "#" || text.starts_with("javascript:") {
                String::new()
            } else {
                self.address(page, raw)
            };
        }
        if self.is_frame(i) {
            let raw = self.attr(i, "src").or_else(|| self.attr(i, "data"));
            return raw
                .filter(|raw| !raw.is_empty())
                .map_or_else(String::new, |raw| {
                    self.address(page, raw)
                        .split('|')
                        .take(2)
                        .collect::<Vec<_>>()
                        .join("|")
                });
        }
        let Some(form) = self.submits(i).then(|| self.form(i)).flatten() else {
            return String::new();
        };
        let set = |text: Option<&str>| text.filter(|text| !text.is_empty()).map(str::to_owned);
        let action = set(self.attr(i, "formaction")).or_else(|| set(self.attr(form, "action")));
        let value = set(self.attr(i, "value")).filter(|_| local == "button");
        if action.is_none() && value.is_none() {
            return String::new();
        }
        format!(
            "form {} {}",
            self.address(page, &action.unwrap_or_default()),
            value.unwrap_or_default()
        )
    }

    fn place(&self, i: usize) -> String {
        let mut parts = Vec::new();
        let mut at = Some(i);
        while let Some(e) = at.filter(|_| parts.len() < 160) {
            if e != i && !self.id(e).is_empty() {
                parts.push("#".to_owned());
                let mut id = String::new();
                for c in self.id(e).chars() {
                    if !c.is_ascii_digit() {
                        id.push(c);
                    } else if !id.ends_with('#') {
                        id.push('#');
                    }
                }
                parts.push(id);
                break;
            }
            let parent = self.nodes[e].parent;
            let local = &self.nodes[e].local;
            let index = parent.map_or(0, |parent| {
                self.nodes[parent]
                    .children
                    .iter()
                    .take_while(|&&at| at != e)
                    .filter(|&&at| &self.nodes[at].local == local)
                    .count()
            });
            parts.push(local.clone());
            parts.push(index.to_string());
            if parent.is_some_and(|parent| !self.element(parent)) {
                parts.push("shadow".to_owned());
            }
            at = self.up(e);
        }
        parts.join("/")
    }

    fn describe(&self, page: &Url, i: usize) -> [[u32; 2]; 7] {
        [
            hint(&self.kind(i)),
            hint(self.id(i)),
            hint(self.test(i)),
            hint(self.attr(i, "name").unwrap_or_default()),
            hint(&self.label(i)),
            hint(&self.destination(page, i)),
            hint(&self.place(i)),
        ]
    }

    /// With `loose`, also one that leads somewhere else.
    fn alike(&self, page: &Url, keys: &[[u32; 2]; 7], loose: bool) -> Vec<usize> {
        if self.nodes.len() >= LIMIT {
            return Vec::new();
        }
        let same = (0..self.nodes.len())
            .filter(|&i| {
                self.element(i)
                    && hint(&self.kind(i)) == keys[0]
                    && hint(&self.label(i)) == keys[4]
                    && (loose || hint(&self.destination(page, i)) == keys[5])
            })
            .collect::<Vec<_>>();
        // A box around nothing but the control is not a second one.
        let around = same
            .iter()
            .flat_map(|&i| self.chain(i).skip(1))
            .collect::<HashSet<_>>();
        // A field with another name is another field. What says nothing and
        // leads nowhere is only the same in the same place.
        let silent = keys[4] == [0; 2] && keys[5] == [0; 2];
        same.into_iter()
            .filter(|i| !around.contains(i))
            .filter(|&i| {
                if self.field(i) && keys[3] != [0; 2] {
                    let mine = hint(self.attr(i, "name").unwrap_or_default());
                    return mine == [0; 2] || mine == keys[3];
                }
                !silent || hint(&self.place(i)) == keys[6]
            })
            .collect()
    }

    fn short(&self, page: &Url, raw: &str) -> Option<[String; 3]> {
        let all = self.address(page, raw);
        let mut parts = all.split('|').map(str::to_owned);
        Some([parts.next()?, parts.next()?, parts.next()?])
    }

    /// The page a link leads to, without what belongs to one visit.
    fn leads_to(&self, page: &Url, raw: &str) -> String {
        let Some([home, path, query]) = self.short(page, raw) else {
            return String::new();
        };
        let items = query
            .split('&')
            .filter(|item| {
                item.rsplit_once('=')
                    .is_some_and(|(_, value)| number(value))
            })
            .collect::<Vec<_>>();
        format!("{home}|{path}|{}", items.join("&"))
    }

    fn picture(&self, page: &Url, i: usize) -> Option<String> {
        const SOURCES: &[&str] = &[
            "data-src",
            "data-original",
            "data-lazy-src",
            "data-srcset",
            "src",
            "poster",
        ];
        let given = SOURCES
            .iter()
            .filter_map(|name| self.attr(i, name))
            .map(|raw| {
                raw.trim()
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .next()
                    .unwrap()
            })
            .find(|raw| {
                let raw = raw.to_lowercase();
                !raw.is_empty() && !raw.starts_with("data:") && !raw.starts_with("blob:")
            });
        if let Some(given) = given {
            let [home, path, query] = self.short(page, given)?;
            let rest = query
                .split('&')
                .filter(|item| !item.is_empty() && !fits("sizes", item.split('=').next().unwrap()))
                .collect::<Vec<_>>();
            return Some(format!("{home}|{path}|{}", rest.join("&")));
        }
        self.attr(i, "src")
            .filter(|raw| raw.encode_utf16().count() >= 200)
            .map(str::to_owned)
    }

    /// What surrounds a control, as target.js reads it.
    fn content(&self, page: &Url, live: &Live, block: usize, own: usize) -> Content {
        let mut content = Content::default();
        self.read(page, live, block, own, true, &mut content);
        // Nobody can say that two pages are the same past what was read.
        if self.nodes.len() >= LIMIT || content.size() > 20_000 {
            content.unlike = self.unlike();
        }
        content
    }

    /// Equal to nothing in another page.
    fn unlike(&self) -> String {
        format!("unlike {}", self.nodes[0].shared)
    }

    /// Everything that is selected on the page, also far away from a control.
    fn chosen(&self, live: &Live, i: usize) -> [u32; 2] {
        if self.nodes.len() >= LIMIT {
            return hint(&self.unlike());
        }
        const SUGGESTS: &[&str] = &[
            "aria-controls",
            "aria-owns",
            "aria-activedescendant",
            "aria-autocomplete",
            "list",
        ];
        let item = self.switched(i);
        // What a field suggests comes and goes while someone types in it.
        let suggests = self.typed(item)
            && (self.role(item, &["combobox"])
                || SUGGESTS.iter().any(|name| self.attr(item, name).is_some()));
        let mut said = (0..self.nodes.len())
            .filter(|&at| self.element(at) && at != item && !self.within(i, at))
            .filter(|&at| {
                let shared = &self.nodes[at].shared;
                if matches!(self.kind(at).as_str(), "input:checkbox" | "input:radio") {
                    return live.checked.contains(shared) && live.shows(shared);
                }
                self.attr(at, "aria-selected") == Some("true")
                    || matches!(self.attr(at, "aria-checked"), Some("true" | "mixed"))
            })
            .filter(|&at| !(suggests && self.role(at, &["option"])))
            .filter_map(|at| {
                let label = self.label(at);
                // The dots below pictures that change by themselves.
                let turning = || {
                    self.chain(at).any(|around| {
                        let class = self.attr(around, "class").unwrap_or_default();
                        self.attr(around, "aria-roledescription") == Some("carousel")
                            || ["carousel", "slider", "swiper", "slick"]
                                .iter()
                                .any(|part| class.contains(part))
                    })
                };
                if self.role(at, &["tab"]) && (letters(&label) == 0 || turning()) {
                    return None;
                }
                let row = self.chain(at).find(|&around| {
                    matches!(self.nodes[around].local.as_str(), "tr" | "li" | "label")
                        || self.role(around, &["row", "listitem", "option"])
                });
                Some(format!("{label}|{}", tidy(&self.text(row.unwrap_or(at)))))
            })
            .collect::<Vec<_>>();
        said.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        hint(&said.join("\n"))
    }

    fn read(
        &self,
        page: &Url,
        live: &Live,
        i: usize,
        own: usize,
        mut counts: bool,
        out: &mut Content,
    ) {
        let node = &self.nodes[i];
        if !self.element(i) {
            out.say(&node.text, counts);
            return;
        }
        let local = node.local.as_str();
        if i == own {
            out.say(" \u{2022} ", false);
            // What is typed or chosen in it is something else.
            if local == "input" || self.typed(i) {
                return;
            }
        } else if self.silent(i) {
            return;
        }
        out.say(" ", false);
        if i != own {
            if let Some(name) = self.attr(i, "aria-label").filter(|name| !name.is_empty()) {
                out.say(name, counts);
                out.say(" ", false);
            }
            for name in [
                "aria-selected",
                "aria-checked",
                "aria-pressed",
                "aria-current",
            ] {
                if let Some(value) = self
                    .attr(i, name)
                    .filter(|value| *value != "false" && !out.plainly)
                {
                    out.say(&format!(" {name}={value} "), false);
                }
            }
        }
        if let Some(style) = self
            .attr(i, "style")
            .filter(|style| style.contains("background"))
            && let Some((_, rest)) = style.split_once("url(")
        {
            let rest = rest.trim_start_matches(['"', '\'']);
            let end = rest.find(['"', '\'', ')']).unwrap_or(rest.len());
            out.pictures.push(cut(&rest[..end], 400));
        }
        if i != own && self.field(i) {
            return self.shown(live, i, counts, out);
        }
        if local == "a"
            && let Some(raw) = self.attr(i, "href").filter(|raw| !raw.is_empty())
        {
            out.say(&format!(" >{} ", self.leads_to(page, raw)), false);
        }
        if matches!(local, "img" | "video") {
            out.say(self.attr(i, "alt").unwrap_or_default(), counts);
            out.say(" ", false);
            if local == "img" || self.attr(i, "poster").is_some_and(|raw| !raw.is_empty()) {
                match self.picture(page, i) {
                    Some(picture) => out.pictures.push(picture),
                    None => out.pending = true,
                }
            }
        }
        counts &= i != own
            && !matches!(local, "button" | "summary" | "input")
            && !self.role(i, &["button"]);
        if let Some(root) = self.shadow(i) {
            for &child in &self.nodes[root].children {
                self.read(page, live, child, own, counts, out);
            }
        }
        for &child in &node.children {
            self.read(page, live, child, own, counts, out);
        }
        out.say(" ", false);
    }

    fn silent(&self, i: usize) -> bool {
        matches!(
            self.nodes[i].local.as_str(),
            "script"
                | "style"
                | "noscript"
                | "template"
                | "head"
                | "link"
                | "meta"
                | "option"
                | "datalist"
        ) || self.attr(i, "hidden").is_some()
    }

    /// A field counts for what it shows. Nothing private is read.
    fn shown(&self, live: &Live, i: usize, counts: bool, out: &mut Content) {
        let kind = self.kind(i);
        let kind = kind.strip_prefix("input:").unwrap_or(&kind);
        let value = self.attr(i, "value").unwrap_or_default();
        match kind {
            "hidden" => {
                if number(value) {
                    out.say(&format!(" ={value} "), false);
                }
                return;
            }
            "button" | "submit" | "reset" | "image" if self.nodes[i].local == "input" => {
                let said = self.attr(i, "value").or_else(|| self.attr(i, "alt"));
                out.say(&format!(" {} ", said.unwrap_or_default()), false);
                return;
            }
            _ => {}
        }
        if self.private(i) {
            return out.say(" * ", false);
        }
        let hint = self.attr(i, "placeholder").unwrap_or_default();
        out.say(&format!(" _{hint} "), false);
        if matches!(kind, "checkbox" | "radio") {
            let on = live.checked.contains(&self.nodes[i].shared);
            out.values.push(if on { "on" } else { "off" }.to_owned());
            return;
        }
        // Without an answer nothing can be the same as this.
        let value = live
            .values
            .get(&self.nodes[i].shared)
            .cloned()
            .flatten()
            .unwrap_or_else(|| format!("changed {}", self.nodes[0].shared));
        if counts {
            out.amount += letters(&value);
        }
        out.values
            .push(value.split_whitespace().collect::<Vec<_>>().join(" "));
    }

    /// A component that shows nothing of what it holds. A field has a closed
    /// tree too, which the browser made for it.
    fn veiled(&self, i: usize) -> bool {
        const HOSTS: &[&str] = &[
            "article",
            "aside",
            "blockquote",
            "body",
            "div",
            "footer",
            "h1",
            "h2",
            "h3",
            "h4",
            "h5",
            "h6",
            "header",
            "main",
            "nav",
            "p",
            "section",
            "span",
        ];
        let node = &self.nodes[i];
        (node.local.contains('-') || HOSTS.contains(&node.local.as_str()))
            && self.shadow(i).is_none()
            && (node.shadow.is_some() || node.local.contains('-'))
            && self.text(i).trim().is_empty()
            && !node.children.iter().any(|&child| self.element(child))
    }

    /// Every field whose value may be read, and what has a size that matters.
    /// The page says what they hold and how large they are.
    pub fn living(&self) -> Vec<(String, Wanted)> {
        // A box as large as the window isn't a form. It is the page.
        let around = (0..self.nodes.len())
            .filter(|&i| self.element(i) && (self.field(i) || self.is_frame(i) || self.veiled(i)))
            .flat_map(|i| self.chain(i).skip(1))
            .collect::<HashSet<_>>();
        let boxes = around
            .into_iter()
            .map(|i| (self.nodes[i].shared.clone(), Wanted::Size));
        // A dialog is called what its first heading says, if that shows.
        let titles = (0..self.nodes.len())
            .filter(|&i| {
                self.element(i) && self.heading(i) && self.chain(i).any(|at| self.dialog(at))
            })
            .map(|i| (self.nodes[i].shared.clone(), Wanted::Size));
        (0..self.nodes.len())
            .filter_map(|i| {
                let wanted = if self.is_frame(i)
                    || self.veiled(i)
                    || self.element(i) && self.field(i) && self.private(i)
                {
                    // Only if it shows. Never what it holds.
                    Wanted::Size
                } else if !self.element(i) || !self.field(i) || self.kind(i) == "input:hidden" {
                    return None;
                } else if !self.typed(i) {
                    Wanted::Size
                } else if self.ordinary(i) {
                    Wanted::Value
                } else {
                    Wanted::Written
                };
                Some((self.nodes[i].shared.clone(), wanted))
            })
            .chain(boxes)
            .chain(titles)
            .collect()
    }

    fn dialog(&self, i: usize) -> bool {
        self.nodes[i].local == "dialog" || self.role(i, &["dialog", "alertdialog"])
    }

    fn heading(&self, i: usize) -> bool {
        matches!(
            self.nodes[i].local.as_str(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "legend"
        ) || self.role(i, &["heading"])
    }

    /// Where everything comes on the page. A shadow tree comes before what
    /// its host holds itself.
    fn order(&self) -> Vec<usize> {
        let mut order = vec![0; self.nodes.len()];
        let mut stack = vec![0];
        let mut next = 0;
        while let Some(i) = stack.pop() {
            if let Some(place) = order.get_mut(i) {
                *place = next;
                next += 1;
                stack.extend(self.nodes[i].children.iter().rev());
                stack.extend(self.nodes[i].shadow);
            }
        }
        order
    }

    /// The closest heading before a control.
    fn heading_in(&self, order: &[usize], block: usize, i: usize) -> String {
        let last = (0..self.nodes.len())
            .filter(|&at| {
                self.element(at)
                    && self.heading(at)
                    && order[at] < order[i]
                    && self.within(block, at)
                    && !self.within(at, i)
            })
            .max_by_key(|&at| order[at]);
        last.map_or_else(String::new, |at| tidy(&self.text(at)))
    }

    /// The name of a dialog.
    fn name(&self, i: usize) -> String {
        let said = self.attr(i, "aria-label").filter(|name| !name.is_empty());
        let named = || {
            let id = self.attr(i, "aria-labelledby")?.split_whitespace().next()?;
            Some(self.text(self.named(id)?))
        };
        tidy(&said.map(str::to_owned).or_else(named).unwrap_or_default())
    }

    /// The closest heading before a control, or the name of its dialog.
    fn title(&self, order: &[usize], block: usize, i: usize) -> [u32; 2] {
        let text = self.heading_in(order, block, i);
        let name = if self.dialog(block) {
            self.name(block)
        } else {
            String::new()
        };
        if text.is_empty() && name.is_empty() {
            [0; 2]
        } else {
            hint(&format!("{name}|{text}"))
        }
    }

    fn place_in(&self, page: &Url, top: bool) -> [u32; 2] {
        if top {
            return [0; 2];
        }
        let parts = self.short(page, page.as_str()).unwrap_or_default();
        hint(&parts.join("|"))
    }

    /// Around the page itself, or around all that is in it.
    fn wider(&self, i: usize) -> bool {
        self.page_wide(i) || self.below(i).into_iter().any(|at| self.page_wide(at))
    }

    /// What was filled in together with this button.
    fn filled(&self, page: &Url, live: &Live, i: usize) -> [u32; 2] {
        let item = self.switched(i);
        let acts = self.presses(page, i);
        let group = || {
            self.chain(item)
                .skip(1)
                .take_while(|&at| !self.page_wide(at))
                .find(|&at| {
                    (0..self.nodes.len()).any(|field| {
                        field != item
                            && self.element(field)
                            && self.field(field)
                            && self.kind(field) != "input:hidden"
                            && live.shows(&self.nodes[field].shared)
                            && self.within(at, field)
                    })
                })
        };
        self.form(item)
            .or_else(|| if acts { group() } else { None })
            .filter(|_| acts || self.typed(item))
            .map_or([0; 2], |block| self.content(page, live, block, i).sums().2)
    }

    /// What the leading page would say is around this. And if another one
    /// reads just the same. Hidden controls count here too, and nothing
    /// shows which boxes lie over the page. That can only refuse too much.
    fn context(
        &self,
        page: &Url,
        top: bool,
        live: &Live,
        i: usize,
        keys: &[[u32; 2]; 7],
    ) -> (Context, bool) {
        const PLENTY: usize = 24;
        // Two lines of text or a small card. Anything longer is a page.
        const CARD: usize = 1000;
        let consent = self.consents(page, top, live, i);
        let beside = |other: &usize| !self.within(*other, i) && !self.within(i, *other);
        let mut others = self.alike(page, keys, false);
        others.retain(beside);
        // Another "Open" a row further on ends this row, wherever it leads.
        let mut akin = if keys[4] == [0; 2] {
            others.clone()
        } else {
            self.alike(page, keys, true)
        };
        akin.retain(beside);
        let apart = |block| !akin.iter().any(|&other| self.within(block, other));
        let chain = self.chain(i).take(65).collect::<Vec<_>>();
        let limit = chain.iter().skip(1).take_while(|&&at| apart(at)).count();
        let peer = |levels: usize, around: &Content| {
            others.iter().any(|&other| {
                self.chain(other).nth(levels).is_none_or(|block| {
                    self.content(page, live, block, other).sums() == around.sums()
                })
            })
        };
        let whole = (!akin.is_empty())
            .then(|| self.content(page, live, chain[limit], i))
            .filter(|whole| whole.size() <= 2000);
        let mut levels = limit;
        let around = whole.unwrap_or_else(|| {
            let mut around = self.content(page, live, i, i);
            levels = 0;
            // All of a dialog counts, and all of a card. Nothing marks a card,
            // so go on while what is around it still reads like one.
            let dialog = self.chain(i).find(|&at| self.dialog(at));
            let inside = |at: usize| dialog.is_some_and(|d| d != at && self.within(d, at));
            for (level, &at) in chain.iter().enumerate().take(limit + 1).skip(1) {
                // The rest of the page has nothing to do with it any more.
                if around.amount > 0 && self.wider(at) {
                    break;
                }
                let more = self.content(page, live, at, i);
                let last = chain[level - 1];
                let enough =
                    around.amount >= PLENTY || around.amount > 0 && last != i && self.dialog(last);
                let ends = consent.is_some() || more.size() > CARD && !inside(last);
                if enough && ends && !peer(levels, &around) {
                    break;
                }
                around = more;
                levels = level;
            }
            around
        });
        let twin = peer(levels, &around);
        let order = self.order();
        let mut scope = 0;
        let mut title = [0; 2];
        for (level, &at) in chain.iter().enumerate() {
            scope = level;
            title = self.title(&order, at, i);
            let over = self.dialog(at) && self.content(page, live, at, i).amount > 0;
            if title != [0; 2] || over {
                break;
            }
        }
        let (text, pictures, values) = around.sums();
        let context = Context {
            up: levels as u8,
            text,
            pictures,
            values,
            form: self.entered(page, live, i, consent),
            chosen: self.behind(page, live, i, consent),
            scope: scope as u8,
            title,
            place: self.place_in(page, top),
        };
        (context, twin)
    }

    /// The same surroundings as in the leading page.
    fn surrounded(
        &self,
        page: &Url,
        top: bool,
        live: &Live,
        i: usize,
        want: &Context,
        consent: Option<usize>,
    ) -> bool {
        let (Some(block), Some(scope)) = (
            self.chain(i).nth(want.up.into()),
            self.chain(i).nth(want.scope.into()),
        ) else {
            return false;
        };
        let here = self.content(page, live, block, i);
        let (text, pictures, values) = here.sums();
        let loading = pictures == [0; 2] || want.pictures == [0; 2];
        text == want.text
            && values == want.values
            && self.entered(page, live, i, consent) == want.form
            && self.behind(page, live, i, consent) == want.chosen
            && (if loading {
                here.amount >= 24
            } else {
                pictures == want.pictures
            })
            && self.title(&self.order(), scope, i) == want.title
            && (consent.is_some() || self.place_in(page, top) == want.place)
    }

    /// Every control that could be the one the leading page named, and that
    /// is about the same thing. Ids never decide.
    pub fn candidates(&self, page: &Url, top: bool, live: &Live, want: &Target) -> Vec<usize> {
        let mut found = self.alike(page, &want.keys, false);
        if let Some(context) = &want.context {
            found.retain(|&i| {
                let consent = want
                    .is(Target::CONSENT)
                    .then(|| self.consents(page, top, live, i))
                    .flatten();
                self.surrounded(page, top, live, i, context, consent)
            });
        }
        found
    }

    fn names(&self, i: usize) -> Vec<String> {
        let mut names = ["name", "aria-label", "placeholder", "title"]
            .iter()
            .filter_map(|name| self.attr(i, name).map(str::to_owned))
            .collect::<Vec<_>>();
        names.extend(self.labels(i).into_iter().map(|at| self.text(at)));
        let refs = self.attr(i, "aria-labelledby").unwrap_or_default();
        names.extend(
            refs.split_whitespace()
                .filter_map(|id| self.named(id))
                .map(|at| self.text(at)),
        );
        names
    }

    /// Takes text, or offers a choice.
    fn typed(&self, i: usize) -> bool {
        let kind = self.kind(i);
        self.editing(i)
            || self.field(i)
                && !matches!(
                    kind.as_str(),
                    "input:button"
                        | "input:submit"
                        | "input:reset"
                        | "input:image"
                        | "input:checkbox"
                        | "input:radio"
                        | "input:range"
                        | "input:color"
                        | "input:file"
                )
    }

    fn completes(&self, i: usize) -> Vec<String> {
        let complete = self.attr(i, "autocomplete").unwrap_or_default();
        complete
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    fn private(&self, i: usize) -> bool {
        matches!(self.kind(i).as_str(), "input:password" | "input:file")
            || self
                .completes(i)
                .iter()
                .any(|word| fits("private_completes", word))
            || self.typed(i)
                && (self.attr(i, "maxlength") == Some("1")
                    || sensitive(self.id(i))
                    || self.names(i).iter().any(|name| sensitive(name)))
    }

    /// Known to be harmless, by its type or by one of its names. An id or an
    /// unknown word says nothing.
    fn ordinary(&self, i: usize) -> bool {
        if self.private(i) {
            return false;
        }
        let kind = self.kind(i);
        if !self.typed(i) {
            return self.nodes[i].local == "input"
                && !matches!(
                    kind.as_str(),
                    "input:image" | "input:submit" | "input:button" | "input:reset"
                );
        }
        if kind == "select" {
            return self.names(i).iter().any(|name| {
                words(name)
                    .iter()
                    .any(|word| word.encode_utf16().count() > 2 && !listed("empty_words", word))
            });
        }
        const TYPES: &[&str] = &[
            "input:search",
            "input:email",
            "input:url",
            "input:date",
            "input:week",
            "input:time",
            "input:datetime-local",
        ];
        let short = self.attr(i, "name").unwrap_or_default().to_lowercase();
        TYPES.contains(&kind.as_str())
            || self.role(i, &["searchbox"])
            || self
                .completes(i)
                .iter()
                .any(|word| fits("known_completes", word))
            || matches!(short.as_str(), "q" | "s" | "k")
            || self.names(i).iter().any(|name| {
                let words = words(name);
                let known = |word: &String| listed("known_words", word);
                words.iter().any(|word| listed("strong_words", word))
                    || words.iter().any(known)
                        && words
                            .iter()
                            .all(|word| known(word) || listed("empty_words", word))
            })
    }

    fn presses(&self, page: &Url, i: usize) -> bool {
        let item = self.switched(i);
        let button = |at: usize| {
            matches!(self.nodes[at].local.as_str(), "button" | "summary")
                || matches!(
                    self.kind(at).as_str(),
                    "input:submit" | "input:image" | "input:button"
                )
                || self.role(at, &["button"])
        };
        if self.chain(item).any(button) {
            return true;
        }
        let link = self.chain(item).find(|&at| {
            matches!(self.nodes[at].local.as_str(), "a" | "area") || self.role(at, &["link"])
        });
        if let Some(link) = link {
            // A script of the page sends this one as a form.
            if ["data-method", "data-turbo-method"]
                .iter()
                .any(|name| self.attr(link, name).is_some())
            {
                return true;
            }
            let href = self.attr(link, "href").unwrap_or_default().trim();
            // One that stays on the page works like a button, too.
            return href.is_empty()
                || href.to_lowercase().starts_with("javascript:")
                || self.short(page, href) == self.short(page, page.as_str());
        }
        const TOGGLES: &[&str] = &["checkbox", "radio", "switch", "slider"];
        !self
            .chain(item)
            .any(|at| self.field(at) || self.role(at, TOGGLES))
    }

    /// What it says on the button, whatever its label says.
    fn face(&self, i: usize) -> String {
        if self.typed(i) {
            String::new()
        } else {
            self.text(i).trim().to_owned()
        }
    }

    fn fits(&self, i: usize, any: &[Simple]) -> bool {
        any.iter().any(|simple| {
            let node = &self.nodes[i];
            self.element(i)
                && simple
                    .local
                    .as_ref()
                    .is_none_or(|local| *local == node.local)
                && simple.id.as_ref().is_none_or(|id| id == self.id(i))
                && simple.class.as_ref().is_none_or(|class| {
                    let all = self.attr(i, "class").unwrap_or_default();
                    all.split_whitespace().any(|one| one == class)
                })
                && simple
                    .attribute
                    .as_ref()
                    .is_none_or(|(name, value, starts)| {
                        self.attr(i, name).is_some_and(|have| match value {
                            Some(value) if *starts => have.starts_with(value),
                            Some(value) => have == value,
                            None => true,
                        })
                    })
        })
    }

    /// The box around a cookie choice: a page that a consent platform serves,
    /// its window with one of its own buttons, or a dialog whose title is
    /// about the cookies of this site and nothing else. Only the innermost
    /// dialog with a title counts.
    fn consents(&self, page: &Url, top: bool, live: &Live, i: usize) -> Option<usize> {
        let shown = self.face(i);
        if !self.presses(page, i) || !choice(&self.label(i)) || !shown.is_empty() && !choice(&shown)
        {
            return None;
        }
        if fits("consent_hosts", page.host_str().unwrap_or_default()) {
            let body = || (0..self.nodes.len()).find(|&at| self.nodes[at].local == "body");
            return self.chain(i).find(|&at| self.dialog(at)).or_else(body);
        }
        let message = !top
            && page
                .query_pairs()
                .any(|(name, _)| fits("consent_queries", &name));
        let messages = if message { &MESSAGES[..] } else { &[] };
        // The first one that shows. Without an answer about it, nobody can say
        // what this dialog is called.
        let first_heading = |at: usize| {
            let mut below = self.below(at);
            below.sort_unstable();
            for at in below.into_iter().filter(|&at| self.heading(at)) {
                let (width, height) = live.sizes.get(&self.nodes[at].shared)?;
                if *width > 0. && *height > 0. {
                    return Some(tidy(&self.text(at)));
                }
            }
            Some(String::new())
        };
        let mut titled = false;
        for at in self.chain(i).take_while(|&at| !self.wider(at)) {
            let platform = PLATFORMS.iter().chain(messages).any(|window| {
                self.fits(at, &window.boxes)
                    && self
                        .chain(i)
                        .find(|&own| self.fits(own, &window.buttons))
                        .is_some_and(|own| own != at && self.within(at, own))
            });
            if platform {
                return Some(at);
            }
            if titled || !self.dialog(at) {
                continue;
            }
            let Some(heading) = first_heading(at) else {
                titled = true;
                continue;
            };
            let mut names = vec![self.name(at), heading];
            names.retain(|name| !name.is_empty());
            titled = !names.is_empty();
            let other = |name: &String| says(RISKS, name) || says(&["consent_refusals"], name);
            if titled && says(&["consent_titles"], &names[0]) && !names.iter().any(other) {
                return Some(at);
            }
        }
        None
    }

    /// "Save my choices" stands for the switches above it, and some of those
    /// only show in their class how they stand.
    fn saves(&self, i: usize) -> bool {
        words(&self.label(i))
            .iter()
            .any(|word| listed("consent_saves", word))
    }

    fn switches(&self, live: &Live, block: usize) -> String {
        if self.nodes.len() >= LIMIT {
            return self.unlike();
        }
        let mut all = self.below(block);
        let order = self.order();
        let mut roots = all.iter().filter_map(|&at| self.nodes[at].shadow);
        // A dialog in a tree of its own, below the box that names it.
        let mut inside = roots.by_ref().collect::<Vec<_>>();
        inside.extend(self.nodes[block].shadow);
        while let Some(root) = inside.pop() {
            for at in self.below(root) {
                inside.extend(self.nodes[at].shadow);
                all.push(at);
            }
        }
        all.sort_unstable_by_key(|&at| order[at]);
        all.into_iter()
            .filter(|&at| self.element(at))
            .filter(|&at| {
                let class = self.attr(at, "class").unwrap_or_default();
                matches!(self.kind(at).as_str(), "input:checkbox" | "input:radio")
                    || self.role(at, &["switch", "checkbox", "radio"])
                    || ["toggle", "switch", "checkbox"]
                        .iter()
                        .any(|part| class.contains(part))
            })
            .map(|at| {
                let on = if self.nodes[at].local == "input" {
                    live.checked.contains(&self.nodes[at].shared).to_string()
                } else {
                    self.attr(at, "aria-checked").unwrap_or_default().to_owned()
                };
                let class = self.attr(at, "class").unwrap_or_default();
                let mut all = class.split_whitespace().collect::<Vec<_>>();
                all.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                all.insert(0, &on);
                all.join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// What is selected on the page. For a cookie choice that is the dialog
    /// as a whole instead, without how its switches stand.
    fn behind(&self, page: &Url, live: &Live, i: usize, consent: Option<usize>) -> [u32; 2] {
        let Some(block) = consent else {
            return self.chosen(live, i);
        };
        let mut all = Content {
            plainly: true,
            ..Content::default()
        };
        self.read(page, live, block, i, true, &mut all);
        let mut text = String::new();
        if all.size() <= 20_000 && self.nodes.len() < LIMIT {
            let ([a, b], ..) = all.sums();
            text = format!("{a},{b}");
        }
        if self.saves(i) {
            text.push('\n');
            text.push_str(&self.switches(live, block));
        }
        hint(&text)
    }

    fn entered(&self, page: &Url, live: &Live, i: usize, consent: Option<usize>) -> [u32; 2] {
        if consent.is_some() && !self.saves(i) {
            [0; 2]
        } else {
            self.filled(page, live, i)
        }
    }

    fn bar(&self, i: usize) -> bool {
        matches!(self.nodes[i].local.as_str(), "header" | "nav" | "footer")
            || self.role(i, &["banner", "navigation", "contentinfo"])
    }

    fn page_wide(&self, i: usize) -> bool {
        matches!(self.nodes[i].local.as_str(), "body" | "main" | "html") || self.role(i, &["main"])
    }

    /// What a page in a frame could ask for. Its own page can't tell.
    fn frame_risk(&self, page: &Url, live: &Live, i: usize) -> Option<Risk> {
        let size = live.sizes.get(&self.nodes[i].shared);
        if size.is_some_and(|(w, h)| *w <= 0. || *h <= 0.) || self.silent(i) {
            return None;
        }
        let src = self
            .attr(i, "src")
            .or_else(|| self.attr(i, "data"))
            .unwrap_or_default();
        let names = [
            Some(src.split(['?', '#']).next().unwrap()),
            self.attr(i, "title"),
            self.attr(i, "name"),
            self.attr(i, "id"),
            self.attr(i, "aria-label"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        let squeezed = plain(&names);
        let asks = list("paying_parts")
            .iter()
            .any(|part| squeezed.contains(part))
            || words(&names).iter().any(|word| {
                word.starts_with("pay")
                    || word.ends_with("pay")
                    || listed("paying_words", word.strip_suffix('s').unwrap_or(word))
            });
        let from = self.base(page).join(src.trim());
        let message = self
            .id(i)
            .strip_prefix("sp_message_iframe_")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()));
        let consent = from.as_ref().is_ok_and(|from| {
            fits("consent_hosts", from.host_str().unwrap_or_default())
                || message
                    && from
                        .query_pairs()
                        .any(|(name, _)| fits("consent_queries", &name))
        });
        if asks && !consent {
            return Some(Risk::Asks);
        }
        let from = from.ok()?;
        if !matches!(from.scheme(), "http" | "https") || from.origin() == page.origin() {
            return None;
        }
        // As low as a field, and not one of the usual sizes of an
        // advertisement. Without an answer it could be a field.
        const ADS: &[(f64, f64)] = &[
            (320., 50.),
            (320., 100.),
            (300., 50.),
            (468., 60.),
            (728., 90.),
            (970., 90.),
        ];
        let field = size.is_none_or(|(w, h)| {
            *h <= 130.
                && *w >= 60.
                && !ADS
                    .iter()
                    .any(|(x, y)| (w - x).abs() < 2. && (h - y).abs() < 2.)
        });
        Some(if field { Risk::Field } else { Risk::Foreign })
    }

    fn leads(&self, i: usize) -> Option<usize> {
        self.chain(i).find(|&at| {
            matches!(self.nodes[at].local.as_str(), "a" | "area") && self.attr(at, "href").is_some()
                || self.role(at, &["link"])
        })
    }

    /// "/orders/1/pay" and "/checkout", but not a headline with such a word.
    fn buys(&self, page: &Url, link: usize) -> bool {
        let Some([_, path, _]) = self.short(page, self.attr(link, "href").unwrap_or_default())
        else {
            return false;
        };
        path.split('/').any(|part| {
            let words = words(part).join(" ");
            ["pay", "order"]
                .iter()
                .any(|name| list(name).iter().any(|item| item.replace('=', "") == words))
        })
    }

    fn guarded(&self, page: &Url, top: bool, live: &Live, i: usize) -> bool {
        let item = self.switched(i);
        let consent = self.consents(page, top, live, item).is_some();
        let acts = self.presses(page, i);
        let link = self.leads(item).filter(|_| !acts);
        let risks = |text: &str| says(RISKS, text);
        if self.nodes.len() >= LIMIT {
            return true;
        }
        if !consent {
            let said = [self.label(item), self.face(item)];
            // Nobody reads that much on a button.
            if said
                .iter()
                .any(|text| risks(text) || acts && text.encode_utf16().count() > 120)
            {
                return true;
            }
        }
        if let Some(link) = link {
            // A link that only loads a page sends nothing around it.
            return self.buys(page, link);
        }
        // A bare "Yes" or "Continue" does what the heading above it says, or
        // the name of its dialog.
        if !consent
            && (risks(&self.heading_in(&self.order(), 0, item))
                || self
                    .chain(item)
                    .any(|at| self.dialog(at) && risks(&self.name(at))))
        {
            return true;
        }
        let elements = || (0..self.nodes.len()).filter(|&at| self.element(at));
        // A closed component the size of a field, with nothing to read.
        let vault = |at: usize| {
            self.veiled(at)
                && live
                    .sizes
                    .get(&self.nodes[at].shared)
                    .is_none_or(|(w, h)| *w >= 80. && (16. ..=200.).contains(h))
        };
        let fields = elements()
            .filter(|&at| self.kind(at) != "input:hidden")
            .filter_map(|at| {
                let private = vault(at) || self.field(at) && self.private(at);
                let text = self.typed(at) && self.nodes[at].local != "select";
                (private || text).then_some((at, private))
            })
            .collect::<Vec<_>>();
        let framed = elements()
            .filter(|&at| self.is_frame(at))
            .filter_map(|at| Some((at, self.frame_risk(page, live, at)?)))
            .collect::<Vec<_>>();
        let form = self.form(item);
        let own_fields = form.is_some() && fields.iter().any(|&(at, _)| self.form(at) == form);
        let group = if own_fields {
            form
        } else {
            self.chain(form.unwrap_or(item))
                .skip(1)
                .take_while(|&at| {
                    let size = live.sizes.get(&self.nodes[at].shared);
                    !size.is_some_and(|(w, h)| *w >= live.window.0 * 0.9 && *h >= live.window.1)
                        && !self.page_wide(at)
                        && !elements().any(|mark| {
                            mark != at
                                && (self.bar(mark) || self.page_wide(mark))
                                && self.within(at, mark)
                        })
                })
                .find(|&at| {
                    fields
                        .iter()
                        .any(|&(field, _)| field != item && self.within(at, field))
                        || framed.iter().any(|(frame, _)| self.within(at, *frame))
                })
        };
        let within = |at: usize| {
            group.is_some_and(|group| self.within(group, at))
                || form.is_some() && self.form(at) == form
        };
        if fields.iter().any(|&(at, private)| private && within(at))
            || framed.iter().any(|(at, _)| within(*at))
        {
            return true;
        }
        let button = |at: usize| {
            matches!(self.nodes[at].local.as_str(), "button" | "summary")
                || matches!(
                    self.kind(at).as_str(),
                    "input:submit" | "input:image" | "input:button"
                )
                || self.role(at, &["button"])
        };
        if !consent
            && group.is_some_and(|group| !self.bar(group))
            && elements().any(|at| {
                (button(at) || self.heading(at))
                    && within(at)
                    && (risks(&self.label(at)) || risks(&self.face(at)))
            })
        {
            return true;
        }
        if consent {
            return false;
        }
        let shows = |at: usize| live.shows(&self.nodes[at].shared);
        framed.iter().any(|(_, risk)| *risk == Risk::Asks)
            || group.is_none()
                && (fields.iter().any(|&(at, private)| private && shows(at))
                    || framed.iter().any(|(_, risk)| *risk == Risk::Field))
    }

    pub fn target(&self, page: &Url, top: bool, i: usize, live: &Live) -> Target {
        let keys = self.describe(page, i);
        let item = self.switched(i);
        let mut state = Vec::new();
        if matches!(self.kind(item).as_str(), "input:checkbox" | "input:radio") {
            let on = live.checked.contains(&self.nodes[item].shared);
            state.extend(["checked".to_owned(), on.to_string(), "false".to_owned()]);
        }
        for name in [
            "aria-expanded",
            "aria-pressed",
            "aria-checked",
            "aria-selected",
        ] {
            if let Some(value) = self.attr(item, name) {
                state.extend([name.to_owned(), value.to_owned()]);
            }
        }
        if self.nodes[item].local == "summary"
            && let Some(parent) = self
                .up(item)
                .filter(|&at| self.nodes[at].local == "details")
        {
            let open = self.attr(parent, "open").is_some();
            state.extend(["open".to_owned(), open.to_string()]);
        }
        let (context, twin) = self.context(page, top, live, i, &keys);
        let mut flags = 0;
        let acts = self.presses(page, i);
        for (flag, set) in [
            (Target::SECRET, self.private(item)),
            (Target::ACTS, acts),
            (
                Target::GUARD,
                (acts || self.leads(item).is_some()) && self.guarded(page, top, live, i),
            ),
            (Target::CONSENT, self.consents(page, top, live, i).is_some()),
            (Target::SELECT, self.nodes[item].local == "select"),
            (
                Target::LABELLED,
                keys[1..6].iter().any(|key| *key != [0; 2]),
            ),
            (Target::TWIN, twin),
            (Target::ORDINARY, self.ordinary(item)),
            (
                Target::UNKNOWN,
                self.typed(item) && !self.private(item) && !self.ordinary(item),
            ),
        ] {
            if set {
                flags |= flag;
            }
        }
        Target {
            origin: fingerprint(&page.origin().ascii_serialization()),
            keys,
            state: hint(&state.join(",")),
            flags,
            context: Some(context),
            ..Target::default()
        }
    }

    /// Where a link goes that asks for a tab of its own.
    pub fn opens(&self, page: &Url, i: usize) -> Option<String> {
        let link = self.chain(i).find(|&at| self.nodes[at].local == "a")?;
        let target = self.attr(link, "target")?;
        if target.is_empty() || matches!(target, "_self" | "_top" | "_parent") {
            return None;
        }
        let url = self.base(page).join(self.attr(link, "href")?).ok()?;
        Some(url.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A page from the record, the way the browser lists its nodes.
    struct Page {
        root: Value,
        live: Live,
        targets: Vec<String>,
        last: usize,
    }

    impl Page {
        fn new(children: &[Value]) -> Self {
            let mut page = Self {
                root: Value::Null,
                live: Live::default(),
                targets: Vec::new(),
                last: 0,
            };
            let body = [json!("body"), json!({})];
            let body = body.into_iter().chain(children.iter().cloned()).collect();
            page.live.window = (1000., 1000.);
            page.root = page.node(&json!(["html", {}, Value::Array(body)]));
            page
        }

        fn node(&mut self, source: &Value) -> Value {
            if let Some(text) = source.as_str() {
                return json!({"type": "node", "value": {"nodeType": 3, "nodeValue": text}});
            }
            self.last += 1;
            let shared = format!("n{}", self.last);
            let all = source.as_array().unwrap();
            let tag = all[0].as_str().unwrap();
            let given = all
                .get(1)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let (own, attributes): (Vec<_>, Vec<_>) = given
                .into_iter()
                .partition(|(name, _)| name.starts_with('#'));
            let own = own.into_iter().collect::<serde_json::Map<_, _>>();
            let attributes = attributes.into_iter().collect::<serde_json::Map<_, _>>();
            let children = all.get(2..).unwrap_or_default();
            if own.contains_key("#target") {
                self.targets.push(shared.clone());
            }
            if own.contains_key("#on") {
                self.live.checked.insert(shared.clone());
            }
            let side = |i: usize, or: f64| {
                own.get("#box")
                    .and_then(|all| all[i].as_f64())
                    .unwrap_or(or)
            };
            self.live
                .sizes
                .insert(shared.clone(), (side(2, 200.), side(3, 40.)));
            let text = |node: &Value| match node {
                Value::String(text) => text.clone(),
                node => node[2].as_str().unwrap_or_default().to_owned(),
            };
            let value = match tag {
                "select" => own
                    .get("#chosen")
                    .and_then(Value::as_u64)
                    .and_then(|i| children.get(i as usize))
                    .or(children.last())
                    .map(text)
                    .unwrap_or_default(),
                "input" | "textarea" => own
                    .get("#value")
                    .or(attributes.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                _ => children
                    .iter()
                    .map(text)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            self.live.values.insert(shared.clone(), Some(value));
            let shadow = match (own.get("#shadow"), own.get("#closed")) {
                (Some(inside), _) => {
                    let inside = inside.as_array().unwrap().clone();
                    let inside = inside
                        .iter()
                        .map(|node| self.node(node))
                        .collect::<Vec<_>>();
                    json!({"sharedId": format!("{shared}s"), "value": {"nodeType": 11, "mode": "open", "children": inside}})
                }
                (_, Some(_)) => json!({"value": {"nodeType": 11, "mode": "closed"}}),
                _ => Value::Null,
            };
            let children = children
                .iter()
                .map(|node| self.node(node))
                .collect::<Vec<_>>();
            json!({"sharedId": shared, "value": {
                "nodeType": 1, "localName": tag, "attributes": attributes,
                "children": children, "shadowRoot": shadow,
            }})
        }
    }

    fn record() -> Vec<Value> {
        let text = include_str!("../../compare/tests/data/described.json");
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_control_is_described_just_like_the_other_engines_describe_it() {
        let mut count = 0;
        for entry in record() {
            let page = Page::new(entry["page"].as_array().unwrap());
            let tree = Tree::parse(&page.root);
            let url = Url::parse(entry["url"].as_str().unwrap()).unwrap();
            let top = entry["top"] == true;
            for (shared, want) in page
                .targets
                .iter()
                .zip(entry["targets"].as_array().unwrap())
            {
                let i = tree.find(shared).unwrap();
                let have = tree.target(&url, top, i, &page.live);
                let have = json!({
                    "keys": have.keys, "state": have.state, "flags": have.flags,
                    "context": have.context,
                });
                assert_eq!(have, *want, "{}", entry["page"]);
                // And it finds itself again, unless something reads the same.
                let target = tree.target(&url, top, i, &page.live);
                let found = tree.candidates(&url, top, &page.live, &target);
                let loading = target.context.unwrap().pictures == [0; 2];
                if !target.is(Target::TWIN) && !loading {
                    assert_eq!(found, [i], "{}", entry["page"]);
                }
                count += 1;
            }
        }
        assert!(count > 200, "{count}");
    }

    #[test]
    fn a_control_is_only_found_where_everything_around_it_is_the_same() {
        // The first pages of the record each have something else around one
        // button, in the same four places.
        let pages = record()[..68]
            .iter()
            .map(|entry| {
                let page = Page::new(entry["page"].as_array().unwrap());
                let tree = Tree::parse(&page.root);
                let i = tree.find(&page.targets[0]).unwrap();
                (page, tree, i)
            })
            .collect::<Vec<_>>();
        let url = Url::parse("https://site.test/").unwrap();
        let mut refused = 0;
        for (a, (page, tree, i)) in pages.iter().enumerate() {
            let want = tree.target(&url, true, *i, &page.live);
            for (b, (other, theirs, j)) in pages.iter().enumerate() {
                let have = theirs.target(&url, true, *j, &other.live);
                let found = theirs.candidates(&url, true, &other.live, &want);
                if a != b && a % 4 == b % 4 {
                    assert!(found.is_empty(), "{a} {b}");
                    refused += 1;
                } else if a == b && !have.is(Target::TWIN) {
                    let loading = want.context.unwrap().pictures == [0; 2];
                    assert!(found == [*j] || loading, "{a}");
                }
            }
        }
        assert_eq!(refused, 68 * 16);
    }

    #[test]
    fn only_a_closed_tree_of_the_page_hides_something() {
        for (tag, closed, hides) in [
            ("my-field", true, true),
            ("my-field", false, true),
            ("div", true, true),
            ("div", false, false),
            ("input", true, false),
            ("video", true, false),
        ] {
            let own = if closed {
                json!({"#closed": 1})
            } else {
                json!({})
            };
            let page = Page::new(&[json!([tag, own])]);
            let tree = Tree::parse(&page.root);
            let i = (0..tree.nodes.len()).find(|&i| tree.nodes[i].local == tag);
            assert_eq!(tree.veiled(i.unwrap()), hides, "{tag} {closed}");
        }
    }

    #[test]
    fn a_control_inside_another_has_a_meaning_of_its_own() {
        let source = json!([
            ["div", {"onclick": "go()"}, ["b", {}, "All of it"]],
            ["a", {"href": "/one"}, ["b", {}, "One"], ["span", {"role": "button"}, "Save"]],
            ["label", {}, ["input", {"type": "checkbox"}], ["i", {}, "Gift"]],
        ]);
        let page = Page::new(source.as_array().unwrap());
        let tree = Tree::parse(&page.root);
        let find = |local: &str, nth: usize| {
            (0..tree.nodes.len())
                .filter(|&i| tree.nodes[i].local == local)
                .nth(nth)
                .unwrap()
        };
        for (control, hit, owns) in [
            (find("div", 0), find("b", 0), true),
            (find("a", 0), find("b", 1), true),
            (find("a", 0), find("span", 0), false),
            (find("label", 0), find("i", 0), true),
            (find("label", 0), find("input", 0), true),
            (find("label", 0), find("b", 0), false),
        ] {
            assert_eq!(tree.owns(control, hit), owns, "{control} {hit}");
        }
    }

    #[test]
    fn a_box_as_large_as_the_window_is_the_page() {
        let source = json!([["div", {}, ["input", {"type": "search"}], ["button", {}, "Sign in"],
            ["div", {}, "We use cookies", ["button", {"#target": 1}, "Accept"]]]]);
        let url = Url::parse("https://site.test/").unwrap();
        let mut page = Page::new(source.as_array().unwrap());
        let tree = Tree::parse(&page.root);
        let i = tree.find(&page.targets[0]).unwrap();
        let guarded = |live: &Live| tree.target(&url, true, i, live).is(Target::GUARD);
        // With a sign-in button in the same small box, it waits.
        assert!(guarded(&page.live));
        let outer = tree.nodes[tree.chain(i).nth(2).unwrap()].shared.clone();
        assert!(tree.living().contains(&(outer.clone(), Wanted::Size)));
        page.live.sizes.insert(outer, (950., 1400.));
        assert!(!guarded(&page.live));
    }

    #[test]
    fn a_private_field_that_does_not_show_holds_nothing_up() {
        for kind in ["password", "file"] {
            let source = json!([["input", {"type": kind}], ["div", {}, "News", ["button", {"#target": 1}, "More"]]]);
            let url = Url::parse("https://site.test/").unwrap();
            let mut page = Page::new(source.as_array().unwrap());
            let tree = Tree::parse(&page.root);
            let i = tree.find(&page.targets[0]).unwrap();
            let guarded = |live: &Live| tree.target(&url, true, i, live).is(Target::GUARD);
            assert!(guarded(&page.live) && guarded(&Live::default()), "{kind}");
            let field = (0..tree.nodes.len()).find(|&i| tree.nodes[i].local == "input");
            let field = tree.nodes[field.unwrap()].shared.clone();
            // It is asked how large it is, and nothing else.
            let asked = tree.living().into_iter().filter(|(id, _)| *id == field);
            assert!(asked.map(|(_, wanted)| wanted).eq([Wanted::Size]), "{kind}");
            page.live.sizes.insert(field, (0., 0.));
            assert!(!guarded(&page.live), "{kind}");
        }
    }

    #[test]
    fn what_a_page_will_not_say_matches_nothing() {
        let source = json!([["div", {}, "Item", ["input", {"aria-label": "Title"}], ["button", {"#target": 1}, "Delete"]]]);
        let url = Url::parse("https://site.test/").unwrap();
        let open = || {
            let page = Page::new(source.as_array().unwrap());
            let tree = Tree::parse(&page.root);
            (page, tree)
        };
        let (page, tree) = open();
        let i = tree.find(&page.targets[0]).unwrap();
        let want = tree.target(&url, true, i, &page.live);
        assert_eq!(tree.candidates(&url, true, &page.live, &want), [i]);
        // No answer about the field, or one that says it was changed.
        for live in [
            Live::default(),
            Live {
                values: page
                    .live
                    .values
                    .keys()
                    .map(|id| (id.clone(), None))
                    .collect(),
                ..Live::default()
            },
        ] {
            assert!(tree.candidates(&url, true, &live, &want).is_empty());
        }
    }
}
