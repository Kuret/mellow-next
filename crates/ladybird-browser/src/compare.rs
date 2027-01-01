//! Questions about the controls of a linked pane, and the input that
//! follows from the answers.
//!
//! Ladybird ignores the sandbox that a script asks for, so the page's own
//! world is all there is. Only answers that can do no harm come from there:
//! sizes, scroll positions and what to hover. A click rests on [`native`]
//! alone, and keys are never passed on.
use crate::{
    browser::{Browser, Rejected, Window},
    input, native,
};
use anyhow::Result;
use mellow_surface::{
    Button, Size, Step, WebAction as W,
    compare::{Area, FrameRef, Point, Probe, Purpose, Reason, Reply, Sample, Target},
};
use serde_json::{Value, json};
use std::{collections::VecDeque, num::NonZeroU32};
use url::Url;

const MIDDLE: Point = Point { x: 32768, y: 32768 };

struct Answer {
    id: NonZeroU32,
    /// Counts the documents of this window.
    page: u64,
    /// The control itself, if the browser named it.
    control: Option<Control>,
}

#[derive(Clone)]
struct Control {
    context: String,
    shared: String,
    opens: Option<String>,
}

#[derive(Default)]
pub struct Questions {
    /// Frames by number. Number one is the first.
    frames: Vec<String>,
    answers: VecDeque<Answer>,
    /// The frames around the control of the last click.
    path: Vec<u32>,
    pressed: Option<Control>,
}

pub enum Outcome {
    Done,
    Dropped,
    Open(String),
}

// What a browser refuses is an answer too. Only a broken channel isn't.
fn allow<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is::<Rejected>() => Ok(None),
        Err(error) => Err(error),
    }
}

fn locate(
    window: &mut Window<'_>,
    locator: Value,
    depth: Option<u32>,
    start: Option<&str>,
) -> Result<Vec<Value>> {
    let mut params = json!({
        "locator": locator,
        "serializationOptions": {"maxDomDepth": depth, "includeShadowTree": "open"},
    });
    if let Some(start) = start {
        params["startNodes"] = json!([{"sharedId": start}]);
    }
    let found = allow(window.command("browsingContext.locateNodes", params))?;
    Ok(found
        .and_then(|found| found["nodes"].as_array().cloned())
        .unwrap_or_default())
}

fn css(selector: &str) -> Value {
    json!({"type": "css", "value": selector})
}

fn shared(node: &Value) -> String {
    node["sharedId"].as_str().unwrap_or_default().to_owned()
}

fn tree(window: &mut Window<'_>) -> Result<native::Tree> {
    let root = locate(window, css(":root"), None, None)?;
    Ok(native::Tree::parse(root.first().unwrap_or(&Value::Null)))
}

/// What the browser's own hit test found under the pointer, innermost last.
fn hovered(window: &mut Window<'_>, tree: &native::Tree) -> Result<Option<usize>> {
    let mut start = None;
    let mut found = None;
    for _ in 0..16 {
        let nodes = locate(window, css(":hover"), Some(0), start.as_deref())?;
        let Some(i) = nodes.last().and_then(|node| tree.find(&shared(node))) else {
            break;
        };
        found = Some(i);
        let Some(root) = tree.shadow(i) else { break };
        start = Some(tree.shared(root).to_owned());
    }
    Ok(found)
}

fn move_to(window: &mut Window<'_>, element: &str) -> Result<bool> {
    let action = json!({
        "type": "pointerMove", "duration": 0, "x": 0, "y": 0,
        "origin": {"type": "element", "element": {"sharedId": element}},
    });
    Ok(allow(input::pointer(window, action))?.is_some())
}

/// Move there, and see that the browser agrees that this is what is there.
fn reaches(window: &mut Window<'_>, tree: &native::Tree, i: usize, reveal: bool) -> Result<bool> {
    for turn in 0..2 {
        if move_to(window, tree.shared(i))?
            && let Some(hit) = hovered(window, tree)?
            && tree.within(i, hit)
        {
            return Ok(true);
        }
        if turn > 0 || !reveal {
            break;
        }
        // Only scrolls. It doesn't matter who answers to this.
        allow(window.command_in_page(
            "e => { e.scrollIntoView({block: 'center', inline: 'nearest', behavior: 'instant'}) }",
            tree.shared(i),
        ))?;
    }
    Ok(false)
}

impl Questions {
    fn number(&mut self, context: &str) -> u32 {
        let i = self
            .frames
            .iter()
            .position(|frame| frame == context)
            .unwrap_or_else(|| {
                self.frames.push(context.to_owned());
                self.frames.len() - 1
            });
        i as u32 + 1
    }

    fn context(&self, window: &str, probe: &Probe) -> Option<String> {
        match probe.frame.last() {
            None => Some(window.to_owned()),
            Some(frame) => self.frames.get(frame.id.checked_sub(1)? as usize).cloned(),
        }
    }

    /// The document inside a frame element, as the browser has it.
    fn inside(
        &mut self,
        browser: &mut Browser,
        parent: &str,
        element: &str,
    ) -> Result<Option<u32>> {
        for child in browser.window(parent).children()? {
            let place = json!({"type": "context", "value": {"context": child}});
            let nodes = locate(&mut browser.window(parent), place, Some(0), None)?;
            if nodes.first().is_some_and(|node| shared(node) == element) {
                return Ok(Some(self.number(&child)));
            }
        }
        Ok(None)
    }

    pub fn ask(
        &mut self,
        browser: &mut Browser,
        window: &str,
        css: Size,
        at: &mut input::Input,
        probe: &Probe,
    ) -> Result<Reply> {
        let (reply, control) = self.answer(browser, window, css, at, probe)?;
        let page = browser.window(window).history()?.committed;
        if self.answers.len() >= 64 {
            self.answers.pop_front();
        }
        self.answers.push_back(Answer {
            id: probe.id,
            page,
            control,
        });
        Ok(reply)
    }

    fn answer(
        &mut self,
        browser: &mut Browser,
        window: &str,
        css: Size,
        at: &mut input::Input,
        probe: &Probe,
    ) -> Result<(Reply, Option<Control>)> {
        let no = |reason| Ok((Reply::stopped(probe.id, reason), None));
        let Some(context) = self.context(window, probe) else {
            return no(Reason::Page);
        };
        match probe.purpose {
            Purpose::Press => {}
            Purpose::Frame => {
                let Some(want) = &probe.expected else {
                    return no(Reason::Page);
                };
                return self.frame(browser, &context, probe, want);
            }
            // The click itself goes to an element, never to a point. So a
            // frame that lies under something else can't be mistaken.
            Purpose::Cover => {
                let Some(&id) = self.path.get(probe.frame.len()) else {
                    return no(Reason::Layout);
                };
                return Ok((framed(probe.id, id, Target::default()), None));
            }
            Purpose::Keyboard | Purpose::Choice | Purpose::Choose => return no(Reason::Sensitive),
            Purpose::Hover
            | Purpose::ScrollX
            | Purpose::ScrollY
            | Purpose::PanX
            | Purpose::PanY
                if !probe.frame.is_empty() =>
            {
                return no(Reason::Control);
            }
            _ => return Ok((self.page(browser, &context, probe)?, None)),
        }
        match &probe.expected {
            None => self.lead(browser, window, &context, css, at, probe),
            Some(want) => self.follow(browser, window, &context, probe, want),
        }
    }

    /// An answer from the page's own world.
    fn page(&self, browser: &mut Browser, context: &str, probe: &Probe) -> Result<Reply> {
        let value = allow(browser.window(context).evaluate(&probe.expression()))?;
        Ok(value
            .as_ref()
            .and_then(Value::as_str)
            .and_then(Reply::parse)
            .filter(|reply| reply.id() == probe.id && !matches!(reply, Reply::Frame { .. }))
            .unwrap_or_else(|| Reply::stopped(probe.id, Reason::Page)))
    }

    fn document(&self, browser: &mut Browser, context: &str) -> Result<Option<Url>> {
        let tree = allow(browser.window(context).address())?.flatten();
        Ok(tree.and_then(|url| Url::parse(&url).ok()))
    }

    fn lead(
        &mut self,
        browser: &mut Browser,
        window: &str,
        context: &str,
        css: Size,
        at: &mut input::Input,
        probe: &Probe,
    ) -> Result<(Reply, Option<Control>)> {
        let no = |reason| Ok((Reply::stopped(probe.id, reason), None));
        let Some(url) = self.document(browser, context)? else {
            return no(Reason::Page);
        };
        if probe.frame.is_empty() {
            let (x, y) = probe.at.pixels(css.width() as f64, css.height() as f64);
            at.motion(&mut browser.window(window), css, x, y)?;
        }
        let tree = tree(&mut browser.window(context))?;
        let Some(leaf) = hovered(&mut browser.window(context), &tree)? else {
            return no(Reason::Layout);
        };
        if tree.is_frame(leaf) {
            let target = tree.target(&url, probe.frame.is_empty(), leaf, &[]);
            let element = tree.shared(leaf).to_owned();
            return match self.inside(browser, context, &element)? {
                Some(id) => Ok((framed(probe.id, id, target), None)),
                None => no(Reason::Page),
            };
        }
        let Some(control) = tree.control(leaf) else {
            return no(Reason::Control);
        };
        let checked = checked(&mut browser.window(context))?;
        let target = tree.target(&url, context == window, control, &checked);
        if target.is(Target::SELECT) {
            return no(Reason::Control);
        }
        // Its size only maps a drag onto the others. The page may say that.
        let area = match self.page(browser, context, probe)? {
            Reply::Hit {
                result: Ok(sample), ..
            } if probe.frame.is_empty() => sample.area,
            _ => Area([
                i32::from(probe.at.x) - 500,
                i32::from(probe.at.y) - 500,
                1000,
                1000,
            ]),
        };
        Ok((hit(probe.id, probe.at, area, target), None))
    }

    fn frame(
        &mut self,
        browser: &mut Browser,
        context: &str,
        probe: &Probe,
        want: &Target,
    ) -> Result<(Reply, Option<Control>)> {
        let no = |reason| Ok((Reply::stopped(probe.id, reason), None));
        let Some(url) = self.document(browser, context)? else {
            return no(Reason::Page);
        };
        let tree = tree(&mut browser.window(context))?;
        let mut found = Vec::new();
        for i in tree.candidates(&url, want).into_iter().take(6) {
            if tree.is_frame(i) && move_to(&mut browser.window(context), tree.shared(i))? {
                found.push(i);
            }
        }
        let Some(i) = tree.only(found, want) else {
            return no(Reason::Control);
        };
        let target = tree.target(&url, probe.frame.is_empty(), i, &[]);
        if target.origin != want.origin {
            return no(Reason::Page);
        }
        let element = tree.shared(i).to_owned();
        match self.inside(browser, context, &element)? {
            Some(id) => Ok((framed(probe.id, id, target), None)),
            None => no(Reason::Page),
        }
    }

    fn follow(
        &mut self,
        browser: &mut Browser,
        window: &str,
        context: &str,
        probe: &Probe,
        want: &Target,
    ) -> Result<(Reply, Option<Control>)> {
        let no = |reason| Ok((Reply::stopped(probe.id, reason), None));
        let Some(url) = self.document(browser, context)? else {
            return no(Reason::Page);
        };
        let tree = tree(&mut browser.window(context))?;
        let candidates = tree.candidates(&url, want);
        if candidates.len() > 8 {
            return no(Reason::Control);
        }
        let mut found = Vec::new();
        for i in candidates {
            if tree.control(i) == Some(i)
                && reaches(&mut browser.window(context), &tree, i, probe.reveal)?
            {
                found.push(i);
            }
        }
        let Some(i) = tree.only(found, want) else {
            return no(Reason::Control);
        };
        let checked = checked(&mut browser.window(context))?;
        let target = tree.target(&url, context == window, i, &checked);
        if target.origin != want.origin {
            return no(Reason::Page);
        }
        self.path = probe.frame.iter().map(|frame| frame.id).collect();
        let control = Control {
            context: context.to_owned(),
            shared: tree.shared(i).to_owned(),
            opens: tree.opens(&url, i),
        };
        // The point stands for nothing. The click goes to the element.
        let area = Area([32768, 32768, 1, 1]);
        Ok((hit(probe.id, MIDDLE, area, target), Some(control)))
    }

    /// Input for a page that gave an answer.
    pub fn deliver(
        &mut self,
        browser: &mut Browser,
        window: &str,
        css: Size,
        scale: (f64, f64),
        input: &mut input::Input,
        (answer, steps): (NonZeroU32, Vec<Step>),
    ) -> Result<Outcome> {
        let state = browser.window(window).history()?;
        let found = self
            .answers
            .iter()
            .rfind(|known| known.id == answer && known.page == state.committed)
            .filter(|_| !state.leaving);
        let Some(control) = found.map(|answer| answer.control.clone()) else {
            if self.pressed.take().is_some() {
                input.release(&mut browser.window(window))?;
            }
            return Ok(Outcome::Dropped);
        };
        for step in steps {
            match (step, &control) {
                // A drag has no place of its own here.
                (Step::Motion(..), Some(_)) => {}
                (Step::Motion(x, y), None) => {
                    input.motion(&mut browser.window(window), css, x * scale.0, y * scale.1)?
                }
                (Step::Scroll(x, y), None) => {
                    input.scroll(&mut browser.window(window), x * scale.0, y * scale.1)?
                }
                (
                    Step::Act(W::Click {
                        button: Button::Left,
                        down,
                        ..
                    }),
                    Some(control),
                ) => {
                    if down {
                        // See once more, right before the button goes down.
                        let tree = tree(&mut browser.window(&control.context))?;
                        let there = match tree.find(&control.shared) {
                            Some(i) => {
                                reaches(&mut browser.window(&control.context), &tree, i, false)?
                            }
                            None => false,
                        };
                        if !there {
                            return Ok(Outcome::Dropped);
                        }
                        self.pressed = Some(control.clone());
                        if control.opens.is_some() {
                            continue;
                        }
                    } else if self.pressed.take().is_none() {
                        continue;
                    } else if let Some(url) = &control.opens {
                        return Ok(Outcome::Open(url.clone()));
                    }
                    input.button(&mut browser.window(&control.context), down)?;
                }
                _ => return Ok(Outcome::Dropped),
            }
        }
        Ok(Outcome::Done)
    }
}

fn checked(window: &mut Window<'_>) -> Result<Vec<String>> {
    Ok(locate(window, css(":checked"), Some(0), None)?
        .iter()
        .map(shared)
        .collect())
}

fn hit(id: NonZeroU32, at: Point, area: Area, target: Target) -> Reply {
    Reply::Hit {
        id,
        result: Ok(Sample {
            at,
            area,
            target,
            ..Sample::default()
        }),
    }
}

fn framed(id: NonZeroU32, frame: u32, target: Target) -> Reply {
    Reply::Frame {
        id,
        frame: FrameRef { id: frame },
        area: Area::WHOLE,
        at: MIDDLE,
        target,
    }
}
