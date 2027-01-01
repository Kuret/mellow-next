//! What a control is, read from the browser instead of from the page.
//!
//! Ladybird runs every script of an automation client in the page's own
//! world. A page can change what such a script sees and says. So a click of
//! a linked comparison never rests on one. The browser itself lists the
//! nodes of a document, and a search for `:hover` shows what its own hit
//! test found under the pointer. This is the same description as target.js
//! makes, for the controls that markup alone can name.
use mellow_surface::compare::{Row, Target, fingerprint};
use serde_json::Value;
use std::collections::BTreeMap;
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

#[derive(Debug, Default)]
pub struct Tree {
    nodes: Vec<Node>,
}

const FIELDS: &[&str] = &["textbox", "combobox", "searchbox", "spinbutton"];
const ROLES: &[&str] = &[
    "button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "option", "slider",
];
/// Parts of names that hold something private. Rather one too many: a button
/// beside such a field then waits for the user.
const PRIVATE: &[&str] = &[
    "pass",
    "pwd",
    "wachtwoord",
    "kennwort",
    "contrase",
    "senha",
    "adgangskode",
    "losenord",
    "salasana",
    "heslo",
    "jelszo",
    "hasło",
    "haslo",
    "парол",
    "密码",
    "密碼",
    "パスワード",
    "비밀번호",
    "card",
    "kaart",
    "karte",
    "carte",
    "tarjeta",
    "cartao",
    "ccnum",
    "cvv",
    "cvc",
    "csc",
    "expir",
    "vervaldatum",
    "ablaufdatum",
    "otp",
    "onetime",
    "pincode",
    "iban",
    "securitycode",
    "verificationcode",
    "verificatiecode",
    "sicherheitscode",
    "einmalcode",
    "2fa",
    "totp",
];
const CONSENT: &[&str] = &[
    "onetrust",
    "ot-sdk",
    "cookie",
    "didomi",
    "usercentrics",
    "uc-banner",
    "sp_message",
    "sp_choice",
    "truste",
    "trustarc",
    "qc-cmp",
    "fc-consent",
    "consent",
    "gdpr",
    "privacy",
    "datenschutz",
];
const DECORATION: &[&str] = &[
    "gclid", "fbclid", "msclkid", "dclid", "gbraid", "wbraid", "_ga", "_gl", "mc_eid",
];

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

fn consent(text: &str) -> bool {
    let text = text.to_lowercase();
    CONSENT.iter().any(|part| text.contains(part))
        || text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| word == "cmp")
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
                .unwrap_or_default(),
        )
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
                !item.is_empty() && !name.starts_with("utm_") && !DECORATION.contains(&name)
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

    fn alike(&self, page: &Url, keys: &[[u32; 2]; 7]) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| {
                self.element(i)
                    && hint(&self.kind(i)) == keys[0]
                    && hint(&self.label(i)) == keys[4]
                    && hint(&self.destination(page, i)) == keys[5]
            })
            .collect()
    }

    fn wording(&self, i: usize) -> [u32; 2] {
        let text = self.text(i);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = cut(&text.to_lowercase(), 4000);
        fingerprint(if text.is_empty() { " " } else { &text })
    }

    /// The row of a control, and if another one reads just the same. Hidden
    /// controls count as well here. That can only refuse too much.
    fn row(&self, page: &Url, i: usize, keys: &[[u32; 2]; 7]) -> (Option<Row>, bool) {
        let mut others = self.alike(page, keys);
        others.retain(|&other| other != i);
        if !others.is_empty() {
            let (mut card, mut levels) = (i, 0);
            while let Some(next) = self.up(card).filter(|_| levels < 64) {
                if others.iter().any(|&other| self.within(next, other)) {
                    break;
                }
                card = next;
                levels += 1;
            }
            let key = self.wording(card);
            let twin = others.iter().any(|&other| {
                let peer = self.chain(other).nth(levels);
                let (mine, id) = (self.id(i), self.id(other));
                peer.is_none_or(|peer| self.wording(peer) == key)
                    && (mine.is_empty() || id.is_empty() || mine == id)
            });
            let up = levels as u8;
            return (Some(Row { up, key }), twin);
        }
        for (levels, at) in self.chain(i).take(12).enumerate() {
            if matches!(self.nodes[at].local.as_str(), "li" | "tr")
                || self.role(at, &["row", "listitem"])
            {
                let short = self.text(at).encode_utf16().count() <= 600;
                let up = levels as u8;
                let key = self.wording(at);
                return (short.then_some(Row { up, key }), false);
            }
        }
        (None, false)
    }

    /// Every control that could be the one the leading page named.
    pub fn candidates(&self, page: &Url, want: &Target) -> Vec<usize> {
        let mut found = self.alike(page, &want.keys);
        if let Some(row) = want.row {
            found.retain(|&i| {
                self.chain(i)
                    .nth(row.up.into())
                    .is_some_and(|at| self.wording(at) == row.key)
            });
        }
        if want.keys[1..6].iter().all(|key| *key == [0; 2]) {
            found.retain(|&i| hint(&self.place(i)) == want.keys[6]);
        }
        found
    }

    /// One of the candidates that the user could hit, if nothing else fits.
    pub fn only(&self, mut found: Vec<usize>, want: &Target) -> Option<usize> {
        let name = |i| hint(self.attr(i, "name").unwrap_or_default());
        for (key, of) in [
            (1, &(|i| hint(self.id(i))) as &dyn Fn(usize) -> [u32; 2]),
            (2, &|i| hint(self.test(i))),
            (3, &name),
        ] {
            if found.len() > 1 && want.keys[key] != [0; 2] {
                let named = found
                    .iter()
                    .copied()
                    .filter(|&i| of(i) == want.keys[key])
                    .collect::<Vec<_>>();
                if !named.is_empty() {
                    found = named;
                }
            }
        }
        let [i] = found[..] else { return None };
        let (mine, theirs) = (name(i), want.keys[3]);
        (!self.field(i) || mine == [0; 2] || theirs == [0; 2] || mine == theirs).then_some(i)
    }

    fn private(&self, i: usize) -> bool {
        if matches!(self.kind(i).as_str(), "input:password" | "input:file") {
            return true;
        }
        let complete = self.attr(i, "autocomplete").unwrap_or_default();
        let complete = complete.to_lowercase();
        if complete.split_whitespace().any(|word| {
            word.starts_with("cc-")
                || matches!(word, "one-time-code" | "current-password" | "new-password")
        }) {
            return true;
        }
        if !matches!(
            self.kind(i).as_str(),
            "textarea"
                | "input:text"
                | "input:tel"
                | "input:number"
                | "input:email"
                | "input:search"
                | "input:url"
        ) && !self.editing(i)
        {
            return false;
        }
        let mut names = ["id", "name", "aria-label", "placeholder", "title"]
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
        self.attr(i, "maxlength") == Some("1")
            || names.iter().any(|name| {
                let name = name
                    .to_lowercase()
                    .chars()
                    .filter(|c| !matches!(c, '-' | '_' | '.' | ':') && !c.is_whitespace())
                    .collect::<String>();
                name == "pin" || PRIVATE.iter().any(|part| name.contains(part))
            })
    }

    fn presses(&self, i: usize) -> bool {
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
            let href = self.attr(link, "href").unwrap_or_default().trim();
            return href.is_empty()
                || href == "#"
                || href.to_lowercase().starts_with("javascript:");
        }
        !self.chain(item).any(|at| self.field(at))
    }

    fn consents(&self, page: &Url, top: bool, i: usize) -> bool {
        // The name of a site only counts in a frame.
        !top && consent(&format!(
            "{}{}",
            page.host_str().unwrap_or_default(),
            page.path()
        )) || self
            .chain(i)
            .take(24)
            .take_while(|&at| self.nodes[at].local != "body")
            .any(|at| {
                let class = cut(self.attr(at, "class").unwrap_or_default(), 200);
                let dialog =
                    self.nodes[at].local == "dialog" || self.role(at, &["dialog", "alertdialog"]);
                consent(&format!("{} {class}", self.id(at))) || dialog && consent(&self.label(at))
            })
    }

    fn guarded(&self, page: &Url, top: bool, i: usize) -> bool {
        let item = self.switched(i);
        let fields = (0..self.nodes.len())
            .filter(|&at| self.element(at) && self.field(at))
            .collect::<Vec<_>>();
        let private = fields
            .iter()
            .copied()
            .filter(|&at| self.private(at))
            .collect::<Vec<_>>();
        if private.is_empty() {
            return false;
        }
        if let Some(form) = self.form(item) {
            return private.iter().any(|&at| self.form(at) == Some(form));
        }
        if self.consents(page, top, item) {
            return false;
        }
        let body = |at: usize| self.nodes[at].local == "body";
        self.chain(item)
            .skip(1)
            .take_while(|&outer| !body(outer))
            .find(|&outer| fields.iter().any(|&at| self.within(outer, at)))
            .map_or_else(
                || private.iter().any(|&at| self.up(at).is_some_and(body)),
                |outer| private.iter().any(|&at| self.within(outer, at)),
            )
    }

    pub fn target(&self, page: &Url, top: bool, i: usize, checked: &[String]) -> Target {
        let keys = self.describe(page, i);
        let item = self.switched(i);
        let mut state = Vec::new();
        if matches!(self.kind(item).as_str(), "input:checkbox" | "input:radio") {
            let on = checked.iter().any(|id| *id == self.nodes[item].shared);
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
        let (row, twin) = self.row(page, i, &keys);
        let mut flags = 0;
        let acts = self.presses(i);
        for (flag, set) in [
            (Target::SECRET, self.private(item)),
            (Target::ACTS, acts),
            (Target::GUARD, acts && self.guarded(page, top, i)),
            (Target::CONSENT, self.consents(page, top, i)),
            (Target::SELECT, self.nodes[item].local == "select"),
            (
                Target::LABELLED,
                keys[1..6].iter().any(|key| *key != [0; 2]),
            ),
            (Target::TWIN, twin),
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
            row,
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
