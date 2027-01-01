//! What one view blocks. WebKit names the main frame only in a response
//! decision. At that point the final address is known, the old document is
//! still there and nothing of the new one has run. WebKit applies changes to
//! lists and scripts before it sees the answer to that same decision.
use crate::{
    Output,
    lists::Set,
    page::WORLD,
    rules::{Gate, Key, Rules},
};
use anyhow::{Result, ensure};
use mellow_blocking::{Document, Kind, Policy, Query, Verdict, page_scripts};
use mellow_surface::WebEvent;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};
use webkit6::{
    UserContentInjectedFrames, UserContentManager, UserScript, UserScriptInjectionTime,
    javascriptcore::Value,
};

const NAMES: &str = include_str!("names.js");
const FRAME: &str = include_str!("frame.js");
/// One document can keep adding frames. Later ones still have the lists.
const MAX_FRAMES: usize = 128;

#[derive(Default)]
struct State {
    choice: Option<bool>,
    attached: Vec<Set>,
    policy: Option<Arc<Policy>>,
    top: String,
    scripts: Vec<UserScript>,
    frames: BTreeMap<String, Document>,
    stopped: Option<String>,
    confirmed: Option<String>,
    /// An address that the app itself asked this view to open.
    expected: Option<String>,
}

/// Where a new view gets its rules.
pub struct Blocking {
    pub gate: Rc<Gate>,
    pub key: Key,
    /// The choice for this view alone, if the host made one.
    pub choice: Option<bool>,
}

pub struct Filtering {
    gate: Rc<Gate>,
    /// The Space of this view, for its whole life.
    key: Key,
    manager: UserContentManager,
    out: Output,
    state: RefCell<State>,
}

fn plain(url: &str) -> &str {
    url.split('#').next().unwrap_or_default()
}

fn stop(policy: &Policy, url: &str) -> bool {
    matches!(
        policy.check(&Query {
            url,
            source: "",
            top: url,
            kind: Kind::Document,
            method: "GET",
        }),
        Verdict::Stop
    )
}

impl State {
    /// Report each stopped address once, although WebKit asks about it twice.
    fn stop(&mut self, url: &str, policy: &Policy) -> Option<bool> {
        if self.confirmed.as_deref() == Some(url) || !stop(policy, url) {
            return None;
        }
        Some(self.stopped.replace(url.to_owned()).as_deref() != Some(url))
    }

    fn confirm(&mut self, url: &str) -> bool {
        if self.stopped.as_deref() != Some(url) {
            return false;
        }
        self.confirmed = self.stopped.take();
        true
    }
}

impl Filtering {
    pub fn install(
        Blocking { gate, key, choice }: Blocking,
        manager: &UserContentManager,
        out: Output,
    ) -> Result<Rc<Self>> {
        let this = Rc::new(Self {
            gate,
            key,
            manager: manager.clone(),
            out,
            state: RefCell::new(State {
                choice,
                ..State::default()
            }),
        });
        let target = Rc::downgrade(&this);
        manager.connect_script_message_with_reply_received(
            Some("names"),
            move |_, value, reply| {
                if let Some(context) = value.context() {
                    let css = target
                        .upgrade()
                        .filter(|_| value.is_string())
                        .and_then(|this| this.generic(&value.to_str()));
                    reply.return_value(&match css {
                        Some(css) => Value::new_string(&context, Some(&css)),
                        None => Value::new_null(&context),
                    });
                }
                true
            },
        );
        ensure!(
            manager.register_script_message_handler_with_reply("names", Some(WORLD)),
            "WebKit could not start cosmetic filtering."
        );
        manager.add_script(&script(&format!("{NAMES}({FRAME});"), Some(WORLD)));
        // The lists are there before any address is known.
        if let Some(rules) = this.gate.current(key) {
            this.attach(Some(&rules));
        }
        this.gate.attach(key, out);
        Ok(this)
    }

    fn attach(&self, rules: Option<&Rules>) {
        let wanted: Vec<Set> = rules
            .map(|rules| rules.lists().map(Clone::clone).into())
            .unwrap_or_default();
        let mut state = self.state.borrow_mut();
        if wanted.len() == state.attached.len()
            && wanted
                .iter()
                .zip(&state.attached)
                .all(|(a, b)| Rc::ptr_eq(a, b))
        {
            return;
        }
        self.manager.remove_all_filters();
        for filter in wanted.iter().flat_map(|set| set.iter()) {
            self.manager.add_filter(filter);
        }
        state.attached = wanted;
    }

    /// A navigation or redirect of the main frame has started. True means
    /// that it must not continue.
    pub fn starting(&self, url: &str, redirect: bool) -> bool {
        let Some(policy) = self.policy() else {
            return true;
        };
        let report = {
            let mut state = self.state.borrow_mut();
            if !redirect && state.confirmed.as_deref() != Some(url) {
                state.confirmed = None;
                state.stopped = None;
            }
            state.stop(url, &policy)
        };
        if report == Some(true) {
            self.out.send(WebEvent::Stopped { url: url.into() });
        }
        report.is_some()
    }

    pub fn key(&self) -> Key {
        self.key
    }

    pub fn expect(&self, url: &str) {
        self.state.borrow_mut().expected = Some(url.to_owned());
    }

    /// The decision before a request. `main` says that the kind of
    /// navigation leaves no doubt about its frame. An embedded frame that
    /// wants a malicious page is left to the lists, which block it.
    pub fn refuses(&self, url: &str, main: bool, redirect: bool) -> bool {
        let expected = self
            .state
            .borrow_mut()
            .expected
            .take_if(|known| known == url);
        (main || expected.is_some()) && self.starting(url, redirect)
    }

    fn policy(&self) -> Option<Arc<Policy>> {
        let choice = self.state.borrow().choice;
        self.gate.current(self.key)?.policy(choice).ok()
    }

    /// The main response. Prepare for the document that replaces this one.
    /// False means that it must not open.
    pub fn document(&self, url: &str) -> bool {
        if self.starting(url, true) {
            return false;
        }
        let (Some(rules), Some(policy)) = (self.gate.current(self.key), self.policy()) else {
            return false;
        };
        let active = policy.active(url);
        self.attach(active.then_some(&rules));
        {
            let mut state = self.state.borrow_mut();
            for old in state.scripts.drain(..) {
                self.manager.remove_script(&old);
            }
            state.frames.clear();
            state.policy = active.then_some(policy);
            state.top = url.to_owned();
        }
        self.frame(url);
        true
    }

    /// The response for any document in this page.
    pub fn frame(&self, url: &str) {
        let mut state = self.state.borrow_mut();
        let key = plain(url);
        if state.frames.len() >= MAX_FRAMES || state.frames.contains_key(key) {
            return;
        }
        let Some(policy) = state.policy.clone() else {
            return;
        };
        let document = policy.document(url, &state.top);
        let code = page_scripts(url, &document);
        for (code, world) in [(code.main, None), (code.isolated, Some(WORLD))] {
            if !code.is_empty() {
                let code = format!("(location => {{\n{code}\n}})({FRAME});");
                let script = script(&code, world);
                self.manager.add_script(&script);
                state.scripts.push(script);
            }
        }
        state.frames.insert(key.to_owned(), document);
    }

    /// The page cache brings back a document without a response. Its own
    /// scripts are still in place. Only the lists depend on the address.
    pub fn committed(&self, url: &str) {
        let same = plain(&self.state.borrow().top) == plain(url);
        let active = if same {
            self.state.borrow().policy.is_some()
        } else {
            let policy = self.policy().filter(|policy| policy.active(url));
            let rules = self.gate.current(self.key).filter(|_| policy.is_some());
            self.attach(rules.as_ref());
            let mut state = self.state.borrow_mut();
            state.top = url.to_owned();
            state.policy = policy;
            state.policy.is_some()
        };
        let mut state = self.state.borrow_mut();
        state.confirmed = None;
        state.stopped = None;
        drop(state);
        // WebKit tells nobody what it blocked.
        self.out.send(WebEvent::Filtering {
            enabled: active,
            blocked: 0,
            recent: Vec::new(),
        });
    }

    pub fn confirm(&self, url: &str) -> bool {
        self.state.borrow_mut().confirm(url)
    }

    /// The older protocol switches one view. Returns false without a change.
    pub fn choose(&self, active: bool) -> bool {
        self.state.borrow_mut().choice.replace(active) != Some(active)
    }

    /// None ends the questions of this frame.
    fn generic(&self, message: &str) -> Option<String> {
        #[derive(serde::Deserialize)]
        struct Names {
            url: String,
            classes: Vec<String>,
            ids: Vec<String>,
        }
        let names: Names = serde_json::from_str(message).ok()?;
        let state = self.state.borrow();
        let document = state.frames.get(&names.url)?;
        if !document.generic || names.classes.len() > 500 || names.ids.len() > 500 {
            return None;
        }
        fn slices(list: &[String]) -> Vec<&str> {
            list.iter().map(String::as_str).collect()
        }
        let selectors = state.policy.as_ref()?.selectors(
            document,
            &slices(&names.classes),
            &slices(&names.ids),
        );
        Some(
            selectors
                .iter()
                .map(|selector| format!("{selector}{{display:none!important}}\n"))
                .collect(),
        )
    }
}

impl Drop for Filtering {
    fn drop(&mut self) {
        self.gate.detach(self.key, self.out);
    }
}

fn script(code: &str, world: Option<&str>) -> UserScript {
    let frames = UserContentInjectedFrames::AllFrames;
    let time = UserScriptInjectionTime::Start;
    match world {
        Some(world) => UserScript::for_world(code, frames, time, world, &[], &[]),
        None => UserScript::new(code, frames, time, &[], &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_page_that_was_just_stopped_can_be_confirmed_once() {
        let evil = "https://evil.test/";
        let mut state = State {
            stopped: Some(evil.into()),
            ..State::default()
        };
        assert!(!state.confirm("https://other.test/"));
        assert!(state.confirm(evil));
        assert_eq!(state.confirmed.as_deref(), Some(evil));
        assert!(!state.confirm(evil));
    }
}
