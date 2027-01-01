//! Questions about the controls of a linked pane. They run in a world of
//! their own in each document, through Chromium's inspector: the page can't
//! see or change anything there. This process, not a page, looks up which
//! document a frame holds and asks only that one.
//!
//! Each answer stays tied to the documents it came through. Input that
//! follows from it is held back once one of them is gone or is about to go.
use super::{
    devtools::{Observing, Sessions, attach_frames, call, track},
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
    /// As the browser or the document itself says, without the fragment.
    url: String,
}

fn bare(url: &str) -> String {
    url.split('#').next().unwrap_or_default().to_owned()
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
    /// The address of a document that was there before the first question.
    Located(u32, u64),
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
            "Page.frameStartedNavigating"
            | "Page.frameDetached"
            | "Page.frameStoppedLoading"
            | "Page.navigatedWithinDocument" => &params["frameId"],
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
            "Page.navigatedWithinDocument" => {
                frame.url = bare(params["url"].as_str().unwrap_or_default());
            }
            _ => {
                frame.version += 1;
                frame.world = None;
                frame.leaving = method != "Page.frameNavigated";
                frame.url = bare(params["frame"]["url"].as_str().unwrap_or_default());
            }
        }
    }
}

/// Keys go to whatever has focus by then. That has to be the document that
/// gave the answer, and not another frame that the page moved focus to.
struct Focus {
    main: bool,
    url: String,
}

impl Desk {
    fn answered(&self, answer: NonZeroU32) -> Option<&Path> {
        let (_, path) = self.answers.iter().rfind(|(id, _)| *id == answer)?;
        self.holds(path).then_some(path)
    }

    fn focused(&self, answer: NonZeroU32, focus: &Focus) -> bool {
        let Some(&(number, _)) = self.answered(answer).and_then(|path| path.last()) else {
            return false;
        };
        if number == MAIN || focus.main {
            return number == MAIN && focus.main;
        }
        let url = &self.frames[&number].url;
        !url.is_empty() && *url == bare(&focus.url)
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
            let _observing = Observing::new();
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
        self.desk.lock().unwrap().answered(answer).is_some()
    }

    /// True if a key would arrive in the document of this answer.
    pub fn focused(&self, answer: NonZeroU32, browser: &Browser) -> bool {
        let frame = browser.focused_frame();
        let focus = Focus {
            main: frame.as_ref().is_none_or(|frame| frame.is_main() == 1),
            url: frame.map_or_else(String::new, |frame| {
                CefString::from(&frame.url()).to_string()
            }),
        };
        self.desk.lock().unwrap().focused(answer, &focus)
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
            Call::Located(frame, version) => {
                if let Some(url) = message["result"]["result"]["value"].as_str()
                    && let Some(document) = desk.frames.get_mut(&frame)
                    && document.version == version
                {
                    document.url = bare(url);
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
                    if desk.frames[&frame].url.is_empty() {
                        let located = call(
                            host,
                            &session,
                            "Runtime.evaluate",
                            json!({"contextId": world, "expression": "document.URL"}),
                        );
                        desk.calls.insert(located, Call::Located(frame, version));
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }

    /// A page with a frame, and a frame inside that one.
    fn desk() -> Desk {
        let mut desk = Desk::default();
        for (number, name, parent) in [(0, "page", 0), (1, "outer", 0), (2, "inner", 1)] {
            desk.frames.insert(
                number,
                Document {
                    name: name.into(),
                    parent,
                    url: format!("https://{name}.test/"),
                    ..Document::default()
                },
            );
        }
        for (answer, path) in [(1, vec![0]), (2, vec![0, 1]), (3, vec![0, 1, 2])] {
            let path = path.into_iter().map(|number| (number, 0)).collect();
            desk.answers.push_back((id(answer), path));
        }
        desk
    }

    fn holding(desk: &Desk) -> Vec<u32> {
        (1..=3)
            .filter(|answer| desk.answered(id(*answer)).is_some())
            .collect()
    }

    fn probe(frame: &[u32]) -> Probe {
        serde_json::from_value(json!({
            "id": 9, "at": {"x": 1, "y": 1}, "purpose": "Press", "expected": null,
            "frame": frame.iter().map(|id| json!({"id": id})).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    #[test]
    fn an_answer_holds_until_a_document_on_its_way_goes() {
        let start = |frame: &str, kind: &str| {
            (
                "Page.frameStartedNavigating",
                json!({"frameId": frame, "navigationType": kind}),
            )
        };
        let arrive = |frame: &str| {
            (
                "Page.frameNavigated",
                json!({"frame": {"id": frame, "url": "https://next.test/"}}),
            )
        };
        let stop = |frame: &str| ("Page.frameStoppedLoading", json!({"frameId": frame}));
        let gone = |reason: &str| {
            (
                "Page.frameDetached",
                json!({"frameId": "outer", "reason": reason}),
            )
        };
        let within = (
            "Page.navigatedWithinDocument",
            json!({"frameId": "outer", "url": "https://outer.test/#b"}),
        );
        for (events, holds) in [
            (vec![], vec![1, 2, 3]),
            // A step within a document leaves it in place.
            (vec![start("page", "sameDocument")], vec![1, 2, 3]),
            (vec![start("page", "historySameDocument")], vec![1, 2, 3]),
            (vec![within], vec![1, 2, 3]),
            // Anything else can replace it at any moment.
            (vec![start("page", "differentDocument")], vec![]),
            (vec![start("page", "reload")], vec![]),
            (vec![start("outer", "differentDocument")], vec![1]),
            (vec![start("inner", "differentDocument")], vec![1, 2]),
            (vec![arrive("page")], vec![]),
            (vec![arrive("outer")], vec![1]),
            (
                vec![start("outer", "reload"), arrive("outer"), stop("outer")],
                vec![1],
            ),
            // A download ends without another document.
            (
                vec![start("outer", "differentDocument"), stop("outer")],
                vec![1, 2, 3],
            ),
            (vec![gone("remove")], vec![1]),
            (vec![gone("swap")], vec![1]),
            // Nobody asked about this one.
            (
                vec![arrive("other"), start("other", "reload")],
                vec![1, 2, 3],
            ),
        ] {
            let mut desk = desk();
            for (method, params) in &events {
                desk.event(method, params);
            }
            assert_eq!(holding(&desk), holds, "{events:?}");
        }
        // A page that is about to go gets no new question either.
        for (leaving, asked) in [("page", 0), ("outer", 1), ("inner", 2)] {
            let mut desk = desk();
            let (method, params) = start(leaving, "differentDocument");
            desk.event(method, &params);
            let paths = [&[][..], &[1], &[1, 2]];
            let open = paths
                .iter()
                .filter(|path| desk.path(&probe(path)).is_some());
            assert_eq!(open.count(), asked, "{leaving}");
        }
        assert!(desk().path(&probe(&[7])).is_none());
        assert!(desk().answered(id(4)).is_none());
    }

    #[test]
    fn a_key_needs_focus_in_the_document_that_answered() {
        let on = |main, url: &str| Focus {
            main,
            url: url.into(),
        };
        let page = on(true, "https://page.test/");
        let outer = on(false, "https://outer.test/#part");
        let inner = on(false, "https://inner.test/");
        let desk = desk();
        for (answer, focus, goes) in [
            (1, &page, true),
            (1, &outer, false),
            (2, &page, false),
            (2, &outer, true),
            (2, &inner, false),
            (3, &outer, false),
            (3, &inner, true),
            (4, &page, false),
        ] {
            assert_eq!(
                desk.focused(id(answer), focus),
                goes,
                "{answer} {}",
                focus.url
            );
        }
        // The address of the document isn't known yet.
        let mut desk = self::desk();
        desk.frames.get_mut(&1).unwrap().url.clear();
        assert!(!desk.focused(id(2), &on(false, "")));
        let next = json!({"frameId": "outer", "url": "https://outer.test/next#a"});
        desk.event("Page.navigatedWithinDocument", &next);
        assert!(desk.focused(id(2), &on(false, "https://outer.test/next")));
        // And never in one that is on its way out.
        desk.event("Page.frameStartedNavigating", &json!({"frameId": "page"}));
        assert!(!desk.focused(id(1), &page));
    }

    #[test]
    fn a_frame_is_asked_through_the_renderer_that_holds_it() {
        let desk = desk();
        let sessions = Sessions::default();
        assert_eq!(desk.session(&sessions, 2), "");
        sessions.lock().unwrap().insert("s1".into(), "outer".into());
        assert_eq!(desk.session(&sessions, 0), "");
        assert_eq!(desk.session(&sessions, 1), "s1");
        // It has no renderer of its own, so its parent's has it.
        assert_eq!(desk.session(&sessions, 2), "s1");
        sessions.lock().unwrap().insert("s2".into(), "inner".into());
        assert_eq!(desk.session(&sessions, 2), "s2");
        assert_eq!(desk.session(&sessions, 9), "");
    }
}
