//! Expose the visible document to the shell's screen reader. Do not join
//! the user's accessibility bus from a private WebKit process. A reply
//! to the isolated script can wake an idle reader without evaluating a
//! script with a transient user gesture.
use crate::{Output, page::WORLD};
use anyhow::{Result, ensure};
use mellow_surface::{PageSemantics, WebEvent};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use webkit6::{
    LoadEvent, ScriptMessageReply, UserContentInjectedFrames, UserContentManager, UserScript,
    UserScriptInjectionTime, WebView, javascriptcore as js, prelude::*,
};

#[derive(Default)]
struct Targets {
    serial: u32,
    by_page: HashMap<u32, Target>,
}

struct Target {
    shell: u32,
    focus: bool,
    activate: bool,
}

impl Targets {
    // IDs in the web process are scoped to one document. Never reuse
    // them in the shell after a navigation, replacement or unsubscribe.
    fn publish(&mut self, tree: &mut PageSemantics) -> Option<()> {
        if !tree.valid() {
            return None;
        }
        let mut next = HashMap::new();
        for row in &mut tree.nodes {
            let id = row.id;
            let shell = if let Some(target) = self.by_page.get(&id) {
                target.shell
            } else {
                self.serial = self.serial.checked_add(1)?;
                self.serial
            };
            next.insert(
                id,
                Target {
                    shell,
                    focus: row.can_focus(),
                    activate: row.can_activate(),
                },
            );
            row.id = shell;
        }
        self.by_page = next;
        Some(())
    }

    fn lookup(&self, id: u32, activate: bool) -> Option<u32> {
        self.by_page.iter().find_map(|(&local, target)| {
            (target.shell == id
                && if activate {
                    target.activate
                } else {
                    target.focus
                })
            .then_some(local)
        })
    }
}

struct Pending {
    generation: u32,
    context: js::Context,
    reply: ScriptMessageReply,
}

#[derive(Default)]
struct State {
    generation: u32,
    document: u64,
    targets: Targets,
    pending: Option<Pending>,
}

impl State {
    fn detach(&mut self, out: Output) {
        self.pending = None;
        self.document = self.document.wrapping_add(1);
        if !self.targets.by_page.is_empty() {
            self.targets.by_page.clear();
            out.send(WebEvent::Accessibility(PageSemantics {
                generation: self.generation,
                nodes: vec![],
                truncated: false,
            }));
        }
    }

    fn wait(&mut self, out: Output, value: &js::Value, reply: &ScriptMessageReply) {
        if !value.is_string() {
            return;
        }
        let Some(context) = value.context() else {
            return;
        };
        let request = value.to_str();
        let generation = if request == "start" {
            self.detach(out);
            0
        } else {
            let Some((document, generation)) = request.split_once(' ') else {
                return;
            };
            if document.parse::<u64>().ok() != Some(self.document) || self.pending.is_some() {
                return;
            }
            let Ok(generation) = generation.parse::<u32>() else {
                return;
            };
            generation
        };
        self.pending = Some(Pending {
            generation,
            context,
            reply: reply.clone(),
        });
        if generation != self.generation {
            self.answer(0, false);
        }
    }

    fn answer(&mut self, id: u32, activate: bool) {
        if let Some(pending) = self.pending.take() {
            let command = format!(
                "{} {} {id} {}",
                self.document,
                self.generation,
                u8::from(activate)
            );
            pending
                .reply
                .return_value(&js::Value::new_string(&pending.context, Some(&command)));
        }
    }

    fn receive(&mut self, out: Output, value: &js::Value) {
        if self.generation == 0 || !value.is_string() {
            return;
        }
        let raw = value.to_str();
        if raw.len() > mellow_surface::MAX_PACKET * 2 {
            return;
        }
        let Some((document, data)) = raw.split_once(' ') else {
            return;
        };
        if document.parse::<u64>().ok() != Some(self.document) {
            return;
        }
        let Ok(mut tree) = serde_json::from_str::<PageSemantics>(data) else {
            return;
        };
        if tree.generation == self.generation && self.targets.publish(&mut tree).is_some() {
            out.send(WebEvent::Accessibility(tree));
        }
    }
}

pub struct Reader(Rc<RefCell<State>>);

impl Reader {
    pub fn install(web: &WebView, manager: &UserContentManager, out: Output) -> Result<Self> {
        let state = Rc::new(RefCell::new(State::default()));
        let slot = state.clone();
        manager.connect_script_message_with_reply_received(
            Some("reader"),
            move |_, value, reply| {
                slot.borrow_mut().wait(out, value, reply);
                true
            },
        );
        let sink = state.clone();
        manager.connect_script_message_received(Some("reading"), move |_, value| {
            sink.borrow_mut().receive(out, value);
        });
        ensure!(
            manager.register_script_message_handler_with_reply("reader", Some(WORLD))
                && manager.register_script_message_handler("reading", Some(WORLD)),
            "WebKit could not register the screen reader handlers."
        );
        manager.add_script(&UserScript::for_world(
            include_str!("reader.js"),
            UserContentInjectedFrames::TopFrame,
            UserScriptInjectionTime::Start,
            WORLD,
            &[],
            &[],
        ));
        let nav = state.clone();
        web.connect_load_changed(move |_, stage| {
            if stage == LoadEvent::Committed {
                nav.borrow_mut().detach(out);
            }
        });
        Ok(Self(state))
    }

    pub fn request(&self, generation: u32) {
        let mut state = self.0.borrow_mut();
        if state.generation != generation {
            state.generation = generation;
            state.targets.by_page.clear();
            state.answer(0, false);
        }
    }

    pub fn assist(&self, generation: u32, id: u32, activate: bool) {
        let mut state = self.0.borrow_mut();
        if generation != 0
            && generation == state.generation
            && state
                .pending
                .as_ref()
                .is_some_and(|p| p.generation == generation)
            && let Some(local) = state.targets.lookup(id, activate)
        {
            state.answer(local, activate);
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        *self.0.borrow_mut() = State::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::{PageNode as N, PageRole};
    fn tree(flags: u16) -> PageSemantics {
        PageSemantics {
            generation: 1,
            truncated: false,
            nodes: vec![N {
                id: 11,
                role: PageRole::Button,
                label: "Save".into(),
                flags,
                level: 0,
            }],
        }
    }

    #[test]
    fn only_a_current_focused_control_can_be_activated() {
        let mut targets = Targets::default();
        let mut page = tree(N::FOCUSABLE);
        targets.publish(&mut page).unwrap();
        let id = page.nodes[0].id;
        assert_eq!(targets.lookup(id, false), Some(11));
        assert_eq!(targets.lookup(id, true), None);
        targets
            .publish(&mut tree(N::FOCUSABLE | N::FOCUSED))
            .unwrap();
        assert_eq!(targets.lookup(id, true), Some(11));
        targets.by_page.clear();
        let mut next = tree(N::FOCUSABLE | N::FOCUSED);
        targets.publish(&mut next).unwrap();
        assert_ne!(id, next.nodes[0].id);
        assert_eq!(targets.lookup(id, true), None);
    }
}
