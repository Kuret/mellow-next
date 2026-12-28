//! CEF TreeOnly mode supplies incremental changes. Keep this cache inside
//! the view's helper and project a bounded reading order onto the shell.
use super::*;
use mellow_surface::{PageNode as N, PageRole, PageSemantics};
use std::collections::{HashMap, HashSet};

#[path = "accessibility/node.rs"]
mod node;
use node::Record;

const CAPACITY: usize = 8192;

fn dictionary(val: &DictionaryValue, key: &str) -> Option<DictionaryValue> {
    val.dictionary(Some(&CefString::from(key)))
}
fn list(val: &DictionaryValue, key: &str) -> Option<ListValue> {
    val.list(Some(&CefString::from(key)))
}
fn string(val: &DictionaryValue, key: &str) -> String {
    CefString::from(&val.string(Some(&CefString::from(key)))).to_string()
}
fn int(val: &DictionaryValue, key: &str) -> i32 {
    val.int(Some(&CefString::from(key)))
}

#[derive(Default)]
pub(super) struct Tree {
    generation: u32,
    token: String,
    root: i32,
    focus: i32,
    nodes: HashMap<i32, Record>,
    dirty: bool,
    overflow: bool,
    sent: Option<(Instant, PageSemantics)>,
}

impl Tree {
    fn apply(&mut self, data: DictionaryValue) {
        let id = string(&data, "ax_tree_id");
        let Some(updates) = list(&data, "updates") else {
            return;
        };
        for i in 0..updates.size() {
            let Some(update) = updates.dictionary(i) else {
                continue;
            };
            let root = int(&update, "root_id");
            let info = dictionary(&update, "tree_data");
            // Child frame AX identifiers belong to a different namespace.
            // Never graft their incremental updates into the main document.
            if let Some(info) = &info
                && !string(info, "parent_tree_id").is_empty()
            {
                continue;
            }
            if id != self.token {
                if root == 0 || info.is_none() {
                    continue;
                }
                self.token.clone_from(&id);
                self.root = 0;
            }
            self.dirty = true;
            if root != 0 && root != self.root {
                self.nodes.clear();
                self.root = root;
                self.focus = 0;
                self.overflow = false;
            }
            if let Some(info) = info {
                self.focus = int(&info, "focus_id");
            }
            let clear = int(&update, "node_id_to_clear");
            if clear != 0 {
                let mut pending = vec![clear];
                while let Some(key) = pending.pop() {
                    if let Some(record) = self.nodes.remove(&key) {
                        pending.extend(record.children);
                    }
                }
            }
            if let Some(nodes) = list(&update, "nodes") {
                if nodes.size() > CAPACITY {
                    self.overflow = true;
                }
                for index in 0..nodes.size().min(CAPACITY) {
                    let Some(node) = nodes.dictionary(index) else {
                        continue;
                    };
                    let key = int(&node, "id");
                    if key == 0 {
                        continue;
                    }
                    if self.nodes.len() >= CAPACITY && !self.nodes.contains_key(&key) {
                        self.overflow = true;
                        continue;
                    }
                    self.nodes.insert(key, Record::from_cef(node));
                }
            }
        }
    }

    fn control(&self, generation: u32, id: u32) -> Option<&N> {
        if self.generation != generation || self.root == 0 || id > i32::MAX as u32 {
            return None;
        }
        let row = self.nodes.get(&(id as i32))?;
        let old = self.sent.as_ref()?.1.nodes.iter().find(|n| n.id == id)?;
        if row.hidden
            || row.role != Some(old.role)
            || row.label != old.label
            || row.flags != old.flags & !N::FOCUSED
            || !old.can_focus()
        {
            return None;
        }
        Some(old)
    }

    fn snapshot(&mut self) -> Option<PageSemantics> {
        if self.generation == 0
            || !self.dirty
            || self
                .sent
                .as_ref()
                .is_some_and(|(last, _)| last.elapsed() < Duration::from_millis(70))
        {
            return None;
        }
        self.dirty = false;
        let mut doc = PageSemantics {
            generation: self.generation,
            nodes: Vec::new(),
            truncated: self.overflow,
        };
        let mut pending = vec![(self.root, false)];
        let mut seen = HashSet::new();
        let mut bytes = 0;
        while let Some((id, named)) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(row) = self.nodes.get(&id) else {
                continue;
            };
            if row.hidden {
                continue;
            }
            pending.extend(
                row.children
                    .iter()
                    .rev()
                    .map(|&child| (child, named || row.named)),
            );
            let Some(role) = row.role else {
                continue;
            };
            if named && role == PageRole::Text {
                continue;
            }
            if id != self.focus
                && (doc.nodes.len() + 1 >= PageSemantics::MAX_NODES
                    || bytes + row.label.len() + N::MAX_LABEL > PageSemantics::MAX_LABEL_BYTES)
            {
                doc.truncated = true;
                continue;
            }
            bytes += row.label.len();
            doc.nodes.push(N {
                id: id as u32,
                role,
                label: row.label.clone(),
                flags: row.flags | if id == self.focus { N::FOCUSED } else { 0 },
                level: row.level,
            });
        }
        // Detached subtrees may retain page text. Only keep reachable nodes.
        self.nodes.retain(|key, _| seen.contains(key));
        if self.sent.as_ref().is_some_and(|(_, old)| old == &doc) {
            return None;
        }
        self.sent = Some((Instant::now(), doc.clone()));
        Some(doc)
    }
}

wrap_accessibility_handler! {
    struct Listener { state: Arc<State>, }
    impl AccessibilityHandler {
        fn on_accessibility_tree_change(&self, value: Option<&mut Value>) {
            let mut reader = self.state.reader.lock().unwrap();
            if reader.generation != 0 && let Some(data) = value.and_then(|v| v.dictionary()) {
                reader.apply(data);
            }
        }
    }
}

pub(super) fn handler(state: Arc<State>) -> AccessibilityHandler {
    Listener::new(state)
}

impl State {
    pub(super) fn accessibility(&self, host: &BrowserHost, generation: u32) {
        let mut reader = self.reader.lock().unwrap();
        if reader.generation == generation {
            return;
        }
        let active = reader.generation != 0;
        *reader = Tree {
            generation,
            ..Tree::default()
        };
        drop(reader);
        if active {
            host.set_accessibility_state(cef::State::DISABLED);
        }
        if generation != 0 {
            host.set_accessibility_state(cef::State::ENABLED);
        }
    }

    /// Only a live, focusable node in the projected document can request
    /// focus. In Blink 158 positive AX IDs correspond to DOM node IDs.
    /// No page script, inspector window or debugging socket is involved.
    pub(super) fn assist(
        &self,
        host: &BrowserHost,
        generation: u32,
        id: u32,
        activate: bool,
    ) -> Option<(u16, &'static str)> {
        let reader = self.reader.lock().unwrap();
        let node = reader.control(generation, id)?;
        if activate {
            if reader.focus != id as i32 || !node.can_activate() {
                return None;
            }
            return match node.role {
                PageRole::Link | PageRole::Button => Some((13, "\r")),
                PageRole::Radio | PageRole::Switch | PageRole::CheckBox => Some((32, " ")),
                _ => None,
            };
        }
        drop(reader);
        let mut args = dictionary_value_create()?;
        if args.set_int(Some(&CefString::from("backendNodeId")), id as i32) != 0 {
            host.execute_dev_tools_method(0, Some(&CefString::from("DOM.focus")), Some(&mut args));
        }
        None
    }

    pub(super) fn send_accessibility(&self) {
        let update = self.reader.lock().unwrap().snapshot();
        if let Some(data) = update {
            self.emit(WebEvent::Accessibility(data));
        }
    }
}
