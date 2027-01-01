//! Questions about the controls of a linked pane. They run in a world of
//! their own in each document, through Chromium's inspector: the page can't
//! see or change anything there. This process, not a page, looks up which
//! document a frame holds and asks only that one.
//!
//! Each answer stays tied to the documents it came through. Input that
//! follows from it is held back once one of them is gone or is about to go.
use super::{
    devtools::{Sessions, attach_frames, call, track},
    *,
};
use mellow_surface::compare::{FrameRef, Probe, Reason, Reply, world_script};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    num::NonZeroU32,
};

const WORLD: &str = "Mellow";
const MAIN: u32 = 0;

#[derive(Default)]
struct Document {
    /// Chromium's own name for this frame.
    name: String,
    parent: u32,
    /// Counts the documents that were here.
    version: u64,
    /// A navigation has started and can replace the document at any moment.
    leaving: bool,
    world: Option<i64>,
}

/// The documents on the way to an answer, and which version of each.
type Path = Vec<(u32, u64)>;

struct Question {
    probe: Probe,
    path: Path,
    retried: bool,
}

enum Call {
    Tree,
    World(Question, u64),
    Answer(Question),
    Element(Question, Reply),
    Node(Question, Reply),
}

#[derive(Default)]
struct Desk {
    frames: HashMap<u32, Document>,
    last: u32,
    calls: HashMap<i32, Call>,
    /// Asked before the page had told its own name.
    early: Vec<Probe>,
    answers: VecDeque<(NonZeroU32, Path)>,
}

impl Desk {
    fn numbered(&self, name: &str) -> Option<u32> {
        self.frames
            .iter()
            .find(|(_, frame)| frame.name == name)
            .map(|(number, _)| *number)
    }

    /// The renderer that holds this frame. An empty name is the page's own.
    fn session(&self, sessions: &Sessions, mut frame: u32) -> String {
        let sessions = sessions.lock().unwrap();
        for _ in 0..32 {
            let Some(document) = self.frames.get(&frame) else {
                break;
            };
            if let Some((session, _)) = sessions.iter().find(|(_, name)| **name == document.name) {
                return session.clone();
            }
            if frame == MAIN {
                break;
            }
            frame = document.parent;
        }
        String::new()
    }

    fn path(&self, probe: &Probe) -> Option<Path> {
        [MAIN]
            .into_iter()
            .chain(probe.frame.iter().map(|frame| frame.id))
            .map(|number| {
                let frame = self.frames.get(&number)?;
                (!frame.leaving).then_some((number, frame.version))
            })
            .collect()
    }

    fn holds(&self, path: &Path) -> bool {
        path.iter().all(|(number, version)| {
            self.frames
                .get(number)
                .is_some_and(|frame| !frame.leaving && frame.version == *version)
        })
    }

    fn event(&mut self, method: &str, params: &Value) {
        let name = match method {
            "Page.frameNavigated" => &params["frame"]["id"],
            "Page.frameStartedNavigating" | "Page.frameDetached" | "Page.frameStoppedLoading" => {
                &params["frameId"]
            }
            _ => return,
        };
        let Some(number) = name.as_str().and_then(|name| self.numbered(name)) else {
            return;
        };
        let frame = self.frames.get_mut(&number).unwrap();
        match method {
            "Page.frameStartedNavigating" => {
                frame.leaving |= !matches!(
                    params["navigationType"].as_str(),
                    Some("sameDocument" | "historySameDocument")
                );
            }
            // A download or an empty reply leaves the old document in place.
            "Page.frameStoppedLoading" => frame.leaving = false,
            "Page.frameDetached" if params["reason"] != "swap" => {
                self.frames.remove(&number);
            }
            _ => {
                frame.version += 1;
                frame.world = None;
                frame.leaving = method != "Page.frameNavigated";
            }
        }
    }
}

/// One linked pane's side of the conversation.
#[derive(Clone)]
pub(super) struct Questions {
    desk: Arc<Mutex<Desk>>,
    pub sessions: Sessions,
    state: Arc<State>,
}

wrap_dev_tools_message_observer! {
    struct Replies {
        questions: Questions,
    }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(
            &self,
            browser: Option<&mut Browser>,
            message: Option<&[u8]>,
        ) -> i32 {
            if let Some(Ok(message)) = message.map(serde_json::from_slice::<Value>)
                && let Some(host) = browser.and_then(|browser| browser.host())
            {
                self.questions.receive(&host, &message);
            }
            1
        }
    }
}

impl Questions {
    /// Start before the first page, so no document goes unnoticed.
    pub fn watch(state: Arc<State>, host: &BrowserHost) -> (Self, Option<Registration>) {
        let questions = Self {
            desk: Arc::default(),
            sessions: Sessions::default(),
            state,
        };
        let registration =
            host.add_dev_tools_message_observer(Some(&mut Replies::new(questions.clone())));
        call(host, "", "Page.enable", json!({}));
        attach_frames(host, "");
        let tree = call(host, "", "Page.getFrameTree", json!({}));
        questions
            .desk
            .lock()
            .unwrap()
            .calls
            .insert(tree, Call::Tree);
        (questions, registration)
    }

    pub fn ask(&self, host: &BrowserHost, probe: Probe) {
        let mut desk = self.desk.lock().unwrap();
        if desk.frames.is_empty() {
            desk.early.push(probe);
            return;
        }
        let Some(path) = desk.path(&probe) else {
            drop(desk);
            return self.reply(Reply::stopped(probe.id, Reason::Page));
        };
        if desk.answers.len() >= 256 {
            desk.answers.pop_front();
        }
        desk.answers.push_back((probe.id, path.clone()));
        self.evaluate(
            host,
            &mut desk,
            Question {
                probe,
                path,
                retried: false,
            },
        );
    }

    /// True if every document on the way to this answer is still there.
    pub fn holds(&self, answer: NonZeroU32) -> bool {
        let desk = self.desk.lock().unwrap();
        desk.answers
            .iter()
            .rfind(|(id, _)| *id == answer)
            .is_some_and(|(_, path)| desk.holds(path))
    }

    fn reply(&self, reply: Reply) {
        self.state.emit(WebEvent::Compared(reply));
    }

    fn evaluate(&self, host: &BrowserHost, desk: &mut Desk, question: Question) {
        let &(frame, version) = question.path.last().unwrap();
        let session = desk.session(&self.sessions, frame);
        let document = &desk.frames[&frame];
        let (method, params, next) = match document.world {
            None => (
                "Page.createIsolatedWorld",
                json!({"frameId": document.name, "worldName": WORLD}),
                Call::World(question, version),
            ),
            Some(world) => (
                "Runtime.evaluate",
                json!({
                    "contextId": world, "returnByValue": true,
                    "expression": question.probe.call(),
                }),
                Call::Answer(question),
            ),
        };
        let id = call(host, &session, method, params);
        desk.calls.insert(id, next);
    }

    fn receive(&self, host: &BrowserHost, message: &Value) {
        if let Some(session) = track(&self.sessions, message) {
            call(host, &session, "Page.enable", json!({}));
            attach_frames(host, &session);
            return;
        }
        let mut desk = self.desk.lock().unwrap();
        if let Some(method) = message["method"].as_str() {
            desk.event(method, &message["params"]);
            return;
        }
        let Some(next) = message["id"]
            .as_i64()
            .and_then(|id| desk.calls.remove(&(id as i32)))
        else {
            return;
        };
        let reply = match next {
            Call::Tree => {
                if let Some(name) = message["result"]["frameTree"]["frame"]["id"].as_str() {
                    desk.frames.insert(
                        MAIN,
                        Document {
                            name: name.to_owned(),
                            ..Document::default()
                        },
                    );
                }
                let early = std::mem::take(&mut desk.early);
                drop(desk);
                for probe in early {
                    self.ask(host, probe);
                }
                return;
            }
            Call::World(question, version) => {
                let &(frame, _) = question.path.last().unwrap();
                let world = message["result"]["executionContextId"].as_i64();
                if let Some(world) = world
                    && let Some(document) = desk.frames.get_mut(&frame)
                    && document.version == version
                {
                    document.world = Some(world);
                    let session = desk.session(&self.sessions, frame);
                    call(
                        host,
                        &session,
                        "Runtime.evaluate",
                        json!({"contextId": world, "expression": world_script()}),
                    );
                    return self.evaluate(host, &mut desk, question);
                }
                Reply::stopped(question.probe.id, Reason::Page)
            }
            Call::Answer(mut question) => {
                let id = question.probe.id;
                let &(frame, _) = question.path.last().unwrap();
                if message.get("error").is_some() && !question.retried && desk.holds(&question.path)
                {
                    // The world went away with a document that its frame
                    // never announced.
                    question.retried = true;
                    desk.frames.get_mut(&frame).unwrap().world = None;
                    return self.evaluate(host, &mut desk, question);
                }
                let reply = message["result"]["result"]["value"]
                    .as_str()
                    .and_then(Reply::parse)
                    .filter(|reply| reply.id() == id);
                match reply {
                    Some(reply @ Reply::Frame { .. }) => {
                        let world = desk.frames.get(&frame).and_then(|frame| frame.world);
                        let session = desk.session(&self.sessions, frame);
                        let element = call(
                            host,
                            &session,
                            "Runtime.evaluate",
                            json!({
                                "contextId": world, "expression": "mellowFrame()",
                                "objectGroup": WORLD,
                            }),
                        );
                        desk.calls.insert(element, Call::Element(question, reply));
                        return;
                    }
                    Some(reply) if desk.holds(&question.path) => reply,
                    Some(_) => Reply::stopped(id, Reason::Page),
                    None => Reply::stopped(id, Reason::Page),
                }
            }
            Call::Element(question, reply) => {
                if let Some(element) = message["result"]["result"]["objectId"].as_str() {
                    let &(frame, _) = question.path.last().unwrap();
                    let session = desk.session(&self.sessions, frame);
                    let node = call(
                        host,
                        &session,
                        "DOM.describeNode",
                        json!({"objectId": element}),
                    );
                    call(
                        host,
                        &session,
                        "Runtime.releaseObjectGroup",
                        json!({"objectGroup": WORLD}),
                    );
                    desk.calls.insert(node, Call::Node(question, reply));
                    return;
                }
                Reply::stopped(question.probe.id, Reason::Page)
            }
            Call::Node(question, mut reply) => {
                let &(parent, _) = question.path.last().unwrap();
                if let Some(name) = message["result"]["node"]["frameId"].as_str()
                    && let Reply::Frame { frame, .. } = &mut reply
                    && desk.holds(&question.path)
                {
                    let number = desk.numbered(name).unwrap_or_else(|| {
                        desk.last += 1;
                        let number = desk.last;
                        desk.frames.insert(
                            number,
                            Document {
                                name: name.to_owned(),
                                parent,
                                ..Document::default()
                            },
                        );
                        number
                    });
                    *frame = FrameRef { id: number };
                    reply
                } else {
                    Reply::stopped(question.probe.id, Reason::Page)
                }
            }
        };
        drop(desk);
        self.reply(reply);
    }
}
