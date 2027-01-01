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
    pressed: Option<Held>,
}

/// The button is down on this control.
struct Held {
    control: Control,
    /// The pointer moved on in the leading pane, which can mean that the user
    /// took the click back.
    slid: bool,
}

/// What a list of input does with a control.
#[derive(Debug, PartialEq, Eq)]
enum Turn {
    Down,
    Up,
    /// Let go of the button somewhere else, so nothing is clicked.
    Away,
    /// Part of a click, without anything to do for it.
    Nothing,
    Refuse,
}

/// A click goes to an element, never to a point. So moving only says that the
/// pointer may have left the control.
fn turn(steps: &[Step], held: Option<&mut bool>) -> Turn {
    let mut buttons = steps.iter().filter_map(|step| match step {
        Step::Motion(..) => None,
        Step::Act(W::Click {
            button: Button::Left,
            down,
            ..
        }) => Some(Some(*down)),
        _ => Some(None),
    });
    match (buttons.next(), held) {
        (None, None) => Turn::Nothing,
        (None, Some(slid)) => {
            *slid = true;
            Turn::Nothing
        }
        (Some(None), _) => Turn::Refuse,
        _ if buttons.next().is_some() => Turn::Refuse,
        (Some(Some(true)), _) => Turn::Down,
        (Some(Some(false)), None) => Turn::Nothing,
        (Some(Some(false)), Some(slid)) => {
            if *slid {
                Turn::Away
            } else {
                Turn::Up
            }
        }
    }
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
            && tree.owns(i, hit)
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
        if probe.purpose == Purpose::Press {
            at.calm(&mut browser.window(window))?;
        }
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
        let value = allow(browser.window(context).evaluate(&probe.brief_expression()))?;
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
            return no(Reason::Control);
        };
        let live = live(&mut browser.window(context), &tree)?;
        if tree.is_frame(leaf) {
            let target = tree.target(&url, context == window, leaf, &live);
            let element = tree.shared(leaf).to_owned();
            return match self.inside(browser, context, &element)? {
                Some(id) => Ok((framed(probe.id, id, target), None)),
                None => no(Reason::Page),
            };
        }
        let Some(control) = tree.control(leaf) else {
            return no(Reason::Control);
        };
        let target = tree.target(&url, context == window, control, &live);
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
        Ok((hit(probe.id, probe.at, area, target, &tree), None))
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
        let live = live(&mut browser.window(context), &tree)?;
        let top = probe.frame.is_empty();
        let mut found = Vec::new();
        for i in tree.candidates(&url, top, &live, want).into_iter().take(6) {
            if tree.is_frame(i) && move_to(&mut browser.window(context), tree.shared(i))? {
                found.push(i);
            }
        }
        let [i] = found[..] else {
            return no(Reason::Control);
        };
        let target = tree.target(&url, top, i, &live);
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
        let live = live(&mut browser.window(context), &tree)?;
        let top = context == window;
        let candidates = tree.candidates(&url, top, &live, want);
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
        let [i] = found[..] else {
            return no(Reason::Control);
        };
        let target = tree.target(&url, top, i, &live);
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
        Ok((hit(probe.id, MIDDLE, area, target, &tree), Some(control)))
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
        let Some(control) = control else {
            for step in steps {
                match step {
                    Step::Motion(x, y) => {
                        input.motion(&mut browser.window(window), css, x * scale.0, y * scale.1)?
                    }
                    Step::Scroll(x, y) | Step::Wheel(x, y) => {
                        input.scroll(&mut browser.window(window), x * scale.0, y * scale.1)?
                    }
                    Step::Act(_) => return Ok(Outcome::Dropped),
                }
            }
            return Ok(Outcome::Done);
        };
        match turn(&steps, self.pressed.as_mut().map(|held| &mut held.slid)) {
            Turn::Nothing => {}
            Turn::Refuse => return Ok(Outcome::Dropped),
            Turn::Down => {
                // See once more, right before the button goes down.
                let tree = tree(&mut browser.window(&control.context))?;
                let there = match tree.find(&control.shared) {
                    Some(i) => reaches(&mut browser.window(&control.context), &tree, i, false)?,
                    None => false,
                };
                if !there {
                    return Ok(Outcome::Dropped);
                }
                let opens = control.opens.is_some();
                let context = control.context.clone();
                self.pressed = Some(Held {
                    control,
                    slid: false,
                });
                if !opens {
                    input.button(&mut browser.window(&context), true)?;
                }
            }
            Turn::Up => {
                self.pressed = None;
                if let Some(url) = control.opens {
                    return Ok(Outcome::Open(url));
                }
                input.button(&mut browser.window(&control.context), false)?;
            }
            Turn::Away => {
                let held = self.pressed.take().unwrap().control;
                if held.opens.is_none() && self.leave(browser, window, css, input, &held)? {
                    input.button(&mut browser.window(&held.context), false)?;
                }
                return Ok(Outcome::Dropped);
            }
        }
        Ok(Outcome::Done)
    }

    /// Move to a corner that isn't part of the control. The button stays down
    /// if there is none, because letting go would be a click.
    fn leave(
        &self,
        browser: &mut Browser,
        window: &str,
        css: Size,
        input: &mut input::Input,
        held: &Control,
    ) -> Result<bool> {
        let (right, bottom) = (css.width() as f64 - 1., css.height() as f64 - 1.);
        for (x, y) in [(0., 0.), (right, bottom), (right, 0.), (0., bottom)] {
            input.motion(&mut browser.window(window), css, x, y)?;
            let tree = tree(&mut browser.window(&held.context))?;
            let hit = hovered(&mut browser.window(&held.context), &tree)?;
            let on = tree.find(&held.shared);
            if !matches!((hit, on), (Some(hit), Some(on)) if tree.within(on, hit)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What the fields hold that may be read, and how large the frames are. The
/// page itself says so. It can only keep its own controls from matching.
const LIVE: &str = r#"(wanted, ...all) => JSON.stringify(all.map((e, i) => {
    const { width, height } = e.getBoundingClientRect();
    const size = getComputedStyle(e).visibility === "hidden" ? [0, 0] : [width, height];
    if (wanted[i] === "size") return size;
    const value = e.localName === "select"
        ? (e.options[e.selectedIndex]?.textContent ?? "").trim()
        : /^(?:input|textarea)$/.test(e.localName) ? String(e.value ?? "") : e.textContent.trim();
    const written = e.localName === "input" ? (e.getAttribute("value") ?? "") : "";
    return [...size, wanted[i] === "value" || value === written ? value : null];
}).concat([[innerWidth, innerHeight]]))"#;

fn live(window: &mut Window<'_>, tree: &native::Tree) -> Result<native::Live> {
    let mut live = native::Live {
        checked: locate(window, css(":checked"), Some(0), None)?
            .iter()
            .map(shared)
            .collect(),
        ..native::Live::default()
    };
    let asked = tree.living();
    if asked.len() > 2000 {
        return Ok(live);
    }
    let wanted = asked
        .iter()
        .map(|(_, wanted)| match wanted {
            native::Wanted::Size => "size",
            native::Wanted::Value => "value",
            native::Wanted::Written => "written",
        })
        .collect::<Vec<_>>();
    let elements = asked.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
    let said = allow(window.ask_page(LIVE, &wanted, &elements))?;
    let mut said = said
        .as_ref()
        .and_then(Value::as_str)
        .and_then(|said| serde_json::from_str::<Vec<Value>>(said).ok())
        .filter(|said| said.len() == asked.len() + 1)
        .unwrap_or_default();
    let pair = |value: &Value| {
        let side = |i: usize| value.get(i).and_then(Value::as_f64);
        side(0).zip(side(1))
    };
    live.window = said
        .pop()
        .as_ref()
        .and_then(pair)
        .unwrap_or((f64::MAX, f64::MAX));
    for ((id, _), value) in asked.iter().zip(said) {
        if let Some(size) = pair(&value) {
            live.sizes.insert(id.clone(), size);
        }
        if let Some(value) = value.get(2) {
            live.values
                .insert(id.clone(), value.as_str().map(str::to_owned));
        }
    }
    Ok(live)
}

fn hit(id: NonZeroU32, at: Point, area: Area, target: Target, tree: &native::Tree) -> Reply {
    Reply::Hit {
        id,
        result: Ok(Sample {
            at,
            area,
            target,
            page: tree.mark(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_that_was_taken_back_is_never_finished() {
        let click = |button, down| {
            Step::Act(W::Click {
                button,
                down,
                count: 1,
                modifiers: 0,
            })
        };
        let (down, up) = (click(Button::Left, true), click(Button::Left, false));
        let away = Step::Motion(1., 1.);
        // Input in the order it comes in, and what becomes of each.
        for (lists, turns) in [
            (vec![vec![&down], vec![&up]], vec![Turn::Down, Turn::Up]),
            // A pointer that moves along with the button is the click itself.
            (
                vec![vec![&away, &down], vec![&away, &up]],
                vec![Turn::Down, Turn::Up],
            ),
            (
                vec![vec![&down], vec![&away], vec![&up]],
                vec![Turn::Down, Turn::Nothing, Turn::Away],
            ),
            (
                vec![vec![&down], vec![&away, &away], vec![&away, &up]],
                vec![Turn::Down, Turn::Nothing, Turn::Away],
            ),
            // Nothing is held.
            (
                vec![vec![&away], vec![&up]],
                vec![Turn::Nothing, Turn::Nothing],
            ),
            (vec![vec![&down, &up]], vec![Turn::Refuse]),
        ] {
            let mut held = None;
            for (steps, want) in lists.into_iter().zip(turns) {
                let steps = steps.into_iter().cloned().collect::<Vec<_>>();
                let have = turn(&steps, held.as_mut());
                assert_eq!(have, want, "{steps:?}");
                match have {
                    Turn::Down => held = Some(false),
                    Turn::Up | Turn::Away => held = None,
                    _ => {}
                }
            }
        }
        for other in [
            click(Button::Right, true),
            Step::Scroll(0., 1.),
            Step::Act(W::Text("a".into())),
        ] {
            assert_eq!(turn(&[other], None), Turn::Refuse);
        }
    }
}
