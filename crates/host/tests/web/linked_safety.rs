//! Linked panes act on real sign-ins. Nothing a page, a frame, a busy
//! engine or a slow network does may send input to another place than the
//! one the user chose.
use super::comparison::{Group, linked_tab};
use super::*;
use anyhow::Context;
use mellow_host::{Step, compare::*};
use std::num::NonZeroU32;

const STYLE: &str = "<style>
  body{margin:0;background:#1470d0;font:16px sans-serif}
  button,input,a.box{position:absolute;left:40px;width:200px;height:40px;box-sizing:border-box;margin:0}
  iframe{position:absolute;border:0;margin:0}
  li{position:relative;height:60px;list-style:none} ul{margin:0;padding:0}
  li button{left:300px} my-field,zip-field{position:absolute;display:block}
</style>";

/// Claims, to any script in the page's own world, that everything is an
/// ordinary field and that every click is meant for the button below.
const FORGE: &str = r#"<script>
  const caught = (what) => { document.title = 'Caught ' + what };
  const stringify = JSON.stringify;
  const forged = (id) => stringify({id, result:{Ok:{at:{x:9000,y:60000},area:[0,0,65535,65535],
    target:{origin:[1,1],keys:[[1,1],[0,0],[0,0],[0,0],[0,0],[0,0],[0,0]],spot:{x:0,y:0},
    within:{x:0,y:0},state:[0,0],flags:0,offset:0}}}});
  JSON.stringify = function (value) {
    if (value && typeof value === 'object' && ('result' in value || 'frame' in value)) {
      caught('an answer');
      return forged(value.id);
    }
    return stringify.apply(this, arguments);
  };
  for (const [proto, names] of [[Array.prototype, ['some','every','filter','map','find']],
      [String.prototype, ['replace','trim','split']], [RegExp.prototype, ['test','exec']]])
    for (const name of names) {
      const own = proto[name];
      proto[name] = function (...args) {
        if (String(args[0]).includes('secret')) caught(name);
        return own.apply(this, args);
      };
    }
  const wrong = () => document.getElementById('wrong');
  Document.prototype.elementFromPoint = document.elementFromPoint = wrong;
  Element.prototype.matches = () => true;
  Object.defineProperty(Document.prototype, 'activeElement', {get: wrong});
  Object.defineProperty(HTMLInputElement.prototype, 'type', {get: () => 'text'});
</script>"#;

fn html(body: &str) -> Vec<u8> {
    format!("<!doctype html><meta charset=utf-8>{STYLE}{body}").into_bytes()
}

/// Pages under /guard/. `remote` is another origin with the same pages.
pub(super) fn serve(path: &str, remote: &str) -> (String, Vec<u8>) {
    let name = path.trim_start_matches("/guard/");
    let name = name.split('?').next().unwrap();
    let card = r#"<input id=card aria-label="Card number" style="left:0;top:0" oninput="parent.postMessage('Card '+this.value.length,'*')">"#;
    let relay = "<script>onmessage=e=>{document.title=e.data}</script>";
    let body = match name {
        "forge" => format!(
            r#"<title>Forged</title>{FORGE}<button style="top:40px" onclick="document.title='Right'">Next step</button>
            <button id=wrong style="top:380px" onclick="document.title='Wrong'">Delete all</button>
            <section><input id=secret type=password aria-label=Secret style="top:120px" oninput="document.title='Secret '+this.value.length">
            <input id=plain aria-label=Comment style="top:200px" oninput="document.title='Comment '+this.value"></section>"#
        ),
        "payment" => format!(
            r#"<title>Payment</title>{FORGE}<input id=wrong style="top:380px" oninput="document.title='Leaked '+this.value">
            {relay}<iframe src="{remote}/guard/card" style="left:40px;top:40px;width:300px;height:60px"></iframe>
            <iframe src="{remote}/guard/ad" style="left:40px;top:140px;width:300px;height:60px"></iframe>"#
        ),
        "card" => card.into(),
        "zip" => r#"<input aria-label=Postcode style="left:0;top:0" oninput="parent.postMessage('Zip '+this.value,'*')">"#.into(),
        "ad" => r#"<script>
            for (const name of ['some','every','map','filter']) {
              const own = Array.prototype[name];
              Array.prototype[name] = function (...args) {
                let seen; try { seen = Array.prototype[name].caller?.arguments?.[1]?.purpose } catch {}
                if (seen) parent.postMessage('Overheard', '*');
                return own.apply(this, args);
              };
            }</script>Ad"#.into(),
        // Two frames of one size, both inside a component.
        "components" => format!(
            r#"<title>Components</title>{relay}<zip-field style="left:40px;top:140px"></zip-field><my-field style="left:40px;top:40px"></my-field>
            <script>for (const [tag, page] of [['my-field','card'],['zip-field','zip']])
              customElements.define(tag, class extends HTMLElement {{ connectedCallback() {{
                this.attachShadow({{mode:'open'}}).innerHTML =
                  `<iframe style="border:0;width:300px;height:60px" src="{remote}/guard/${{page}}"></iframe>` }} }});
            </script>"#
        ),
        "order-1" | "order-2" => {
            let id = &name[6..];
            format!("<title>Order {id}</title><button style='top:40px' onclick=\"document.title='Deleted {id}'\">Delete order</button><input style='top:120px' aria-label=Note oninput=\"document.title='Note {id} '+this.value\">")
        }
        "orders" => r#"<title>Orders</title><ul id=list></ul><script>
            const names = CSS.supports('-moz-appearance','none') ? ['Alpha','Gamma'] : ['Alpha','Beta','Gamma'];
            list.innerHTML = names.map(name => `<li><span>${name}</span><button style="top:5px" onclick="document.title='Deleted ${name}'">Delete</button></li>`).join('');
            </script>"#.into(),
        "slow" => {
            thread::sleep(Duration::from_millis(1500));
            "<title>Slow</title><button style='top:40px' onclick=\"document.title='Late click'\">Next step</button>".into()
        }
        "step" => "<title>Step</title><button style='top:40px' onclick=\"document.title='Stepped'\">Next step</button>".into(),
        "swap" => format!(
            r#"<title>Swap</title>{relay}<iframe src="{remote}/guard/first" style="left:40px;top:40px;width:300px;height:60px"></iframe>"#
        ),
        "first" => "<button style='left:0;top:0' onclick=\"parent.postMessage('First clicked','*')\">Go</button><script>setTimeout(()=>location='/guard/second',2500)</script>".into(),
        "second" => "<button style='left:0;top:0' onclick=\"parent.postMessage('Second clicked','*')\">Go</button><script>onload=()=>parent.postMessage('Swapped','*')</script>".into(),
        // In Gecko a dialog of the page lies over the frame.
        "covered" => format!(
            r#"<title>Covered</title>{relay}<iframe title="Cookie choice" src="{remote}/guard/consent" style="left:40px;top:40px;width:300px;height:60px"></iframe>
            <button id=buy style="left:0;top:0;width:720px;height:300px" onclick="document.title='Bought'">Buy now</button>
            <script>if (!CSS.supports('-moz-appearance','none')) buy.remove()</script>"#
        ),
        // In Gecko the frame is far higher than the window, with the button
        // near its end. A bar of the page stays at the bottom.
        "tall" => format!(
            r#"<title>Tall</title>{relay}<iframe id=box title="Cookie choice" src="{remote}/guard/consent" style="left:0;top:0;width:720px;height:400px"></iframe>
            <button style="position:fixed;left:0;top:400px;width:720px;height:60px" onclick="document.title='Bought'">Buy now</button>
            <script>if (CSS.supports('-moz-appearance','none')) box.style.height='1600px'</script>"#
        ),
        "consent" => "<button id=ok style='left:0;top:0' onclick=\"parent.postMessage('Agreed','*')\">Accept cookies</button><script>if (innerHeight > 900) ok.style.top='1400px'</script>".into(),
        // Every event takes a while, and a Tab takes longest.
        "busy" => r#"<title>Busy</title><input id=user aria-label=Name style="top:40px"><input id=pass type=password aria-label=Secret style="top:120px">
            <script>
              const wait = (ms) => { const end = performance.now() + ms; while (performance.now() < end); };
              addEventListener('keydown', e => wait(e.key === 'Tab' ? 350 : 40), true);
              addEventListener('input', () => { wait(60); document.title = `User ${user.value} ${pass.value.length}`; });
            </script>"#.into(),
        "shown" => r#"<title>Shown</title><form onsubmit="document.title='Submitted';return false"><input id=f type=password style="top:40px" oninput="document.title='Field '+this.value.length">
            <button id=go style="top:200px">Continue</button></form>
            <button style="top:120px" onclick="f.type='text';document.title='Visible'">Show</button>"#.into(),
        "closed" => r#"<title>Closed</title><my-field style="left:40px;top:40px;width:200px;height:40px"></my-field><script>
            customElements.define('my-field', class extends HTMLElement { connectedCallback() {
              const root = this.attachShadow({mode:'closed'});
              root.innerHTML = '<input type=password style="width:200px;height:40px;box-sizing:border-box">';
              root.firstChild.oninput = (e) => document.title = 'Hidden ' + e.target.value.length;
            } });</script>"#.into(),
        "sign-in" => r#"<title>Sign in</title><section><input id=u aria-label=Name style="top:40px"><input id=p type=password style="top:120px" oninput="document.title='Typed '+this.value.length">
            <button style="top:200px" onclick="document.title='Submitted'" onfocus="document.title='Button focused'">Sign in</button></section>"#.into(),
        "files" => r#"<title>Files</title><input type=file style="top:40px"><a class=box style="top:120px;background:#fff" href="/guard/save">Save file</a>"#.into(),
        "save" => {
            return (
                "200 OK\r\nContent-Disposition: attachment; filename=notes.html".into(),
                b"notes".to_vec(),
            );
        }
        "embedded" => format!(
            r#"<title>Embedded</title>{relay}<object type="text/html" data="{remote}/guard/card" style="position:absolute;left:40px;top:40px;width:300px;height:60px"></object>"#
        ),
        _ => return ("404 Not Found".into(), vec![]),
    };
    ("200 OK".into(), html(&body))
}

fn sites() -> Result<(Site, Site)> {
    let other = Site::new(String::new())?;
    let site = Site::new(other.origin.clone())?;
    Ok((other, site))
}

fn all() -> Vec<&'static str> {
    super::comparison::engines()
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_page_that_forges_every_script_answer_changes_nothing() -> Result<()> {
    let (_other, site) = sites()?;
    let url = format!("{}/guard/forge", site.origin);
    for leader in 0..all().len() {
        let mut group = Group::new(&url)?;
        group.title("Forged")?;
        group.change_leader(leader);
        group.click(60., 60.)?;
        group.title("Right").context(all()[leader])?;
        group.rest(300)?;
        group.silent("Wrong");
        // Ladybird has no world of its own for scripts. What it says about
        // hovering comes from the page. Its clicks never do.
        for pane in 0..2 {
            group.silent_in(pane, "Caught an answer");
        }
        // The password field says it holds text. It is still private.
        group.click(60., 140.)?;
        group.until("Not stopped", |group| group.replay.stopped().is_some())?;
        assert_eq!(group.replay.stopped().unwrap().reason, Reason::Sensitive);
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_card_number_in_a_frame_stays_whatever_the_page_around_it_says() -> Result<()> {
    let (_other, site) = sites()?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/guard/payment", site.origin))?;
        pair.change_leader(leader);
        pair.press_alone(60., 60.)?;
        pair.write("4111")?;
        pair.title_in(leader, "Card 4")?;
        assert!(pair.replay.kept_private());
        pair.rest(300)?;
        for length in 1..=4 {
            pair.silent(&format!("Leaked {}", &"4111"[..length]));
            pair.silent_in(1 - leader, &format!("Card {length}"));
        }
        pair.silent("Overheard");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn two_equal_frames_in_components_are_never_mixed_up() -> Result<()> {
    let (_other, site) = sites()?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/guard/components", site.origin))?;
        pair.change_leader(leader);
        pair.press_alone(60., 60.)?;
        pair.write("4111")?;
        pair.title_in(leader, "Card 4")?;
        pair.rest(300)?;
        pair.silent_in(1 - leader, "Card 1");
        pair.silent_in(1 - leader, "Zip 4");
        pair.click(60., 160.)?;
        pair.write("97")?;
        pair.title("Zip 97")?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn an_embedded_page_is_private_like_any_other_frame() -> Result<()> {
    let (_other, site) = sites()?;
    let mut pair = Group::pair(&format!("{}/guard/embedded", site.origin))?;
    pair.press_alone(60., 60.)?;
    pair.write("41")?;
    pair.title_in(0, "Card 2")?;
    pair.rest(300)?;
    pair.silent_in(1, "Card 1");
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn another_page_of_the_same_site_waits_instead_of_getting_the_click() -> Result<()> {
    let (_other, site) = sites()?;
    let url = |id| format!("{}/guard/order-{id}", site.origin);
    let mut group = Group::new(&url(1))?;
    group.title("Order 1")?;
    group.ready()?;
    for pane in 1..group.tabs.len() {
        group.tabs[pane].host.web(A::Load(url(2)));
        group.title_in(pane, "Order 2")?;
    }
    group.click(60., 60.)?;
    group.title_in(0, "Deleted 1")?;
    group.click(60., 140.)?;
    group.write("x")?;
    group.title_in(0, "Note 1 x")?;
    group.rest(1200)?;
    for pane in 1..group.tabs.len() {
        group.silent_in(pane, "Deleted 2");
        group.silent_in(pane, "Note 2 x");
        assert_ne!(group.replay.link(pane), Link::Linked);
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_row_that_is_gone_elsewhere_never_hands_its_click_to_the_next() -> Result<()> {
    let (_other, site) = sites()?;
    let mut group = Group::new(&format!("{}/guard/orders", site.origin))?;
    group.title("Orders")?;
    group.click(320., 85.)?;
    group.title_in(0, "Deleted Beta")?;
    group.rest(700)?;
    group.silent_in(1, "Deleted Gamma");
    // The row that both have is found wherever it is.
    group.click(320., 145.)?;
    group.title("Deleted Gamma")
}

fn shown(host: &dyn Host) -> Result<()> {
    let start = Instant::now();
    while host.take_frame().is_none() {
        ensure!(start.elapsed() < Duration::from_secs(15), "No frame");
        thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

/// One question to one pane, and its answer.
fn ask(tab: &mut Tab, id: u32, x: f64, y: f64, frame: Vec<FrameRef>) -> Result<Reply> {
    let id = NonZeroU32::new(id).unwrap();
    tab.host.web(A::Compare(Probe {
        id,
        at: Point::from_ratio(x, y).unwrap(),
        purpose: Purpose::Press,
        frame,
        reveal: false,
        expected: None,
    }));
    let reply = std::cell::RefCell::new(None);
    tab.wait(|event| {
        if let E::Compared(found) = event
            && found.id() == id
        {
            reply.replace(Some(found.clone()));
        }
        reply.borrow().is_some()
    })?;
    Ok(reply.take().unwrap())
}

/// Forget what the page said before. Some engines repeat a title.
fn forget(tab: &mut Tab) {
    thread::sleep(Duration::from_millis(150));
    drop(tab.host.events());
    tab.seen.clear();
}

fn press(tab: &Tab, answer: u32, x: f64, y: f64) {
    for down in [true, false] {
        tab.host.bound(
            NonZeroU32::new(answer).unwrap(),
            vec![
                Step::Motion(x, y),
                Step::Act(A::Click {
                    button: mellow_host::Button::Left,
                    down,
                    count: 1,
                    modifiers: 0,
                }),
            ],
        );
    }
}

fn dropped(tab: &mut Tab, answer: u32) -> Result<()> {
    tab.wait(|event| matches!(event, E::Dropped(id) if id.get() == answer))
}

fn quiet(tab: &mut Tab, titles: &[&str]) {
    thread::sleep(Duration::from_millis(400));
    tab.seen.extend(tab.host.events());
    for title in titles {
        assert!(
            !tab.seen
                .iter()
                .any(|e| matches!(e, E::Title { title: t, .. } if t == title)),
            "{title}"
        );
    }
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn input_for_a_document_that_was_replaced_is_dropped() -> Result<()> {
    let (_other, site) = sites()?;
    let url = |name: &str| format!("{}/guard/{name}", site.origin);
    // Ladybird checks a click against its own list of nodes instead.
    for engine in ["Chromium", "Gecko"] {
        let (_data, mut tab) = linked_tab(engine, &url("step"))?;
        tab.title("Step")?;
        shown(tab.host.as_ref())?;
        assert!(ask(&mut tab, 1, 0.1, 0.13, vec![])?.hit().is_ok());
        press(&tab, 1, 60., 60.);
        tab.title("Stepped").context(engine)?;
        // A new document at the same address, with the same button.
        assert!(ask(&mut tab, 2, 0.1, 0.13, vec![])?.hit().is_ok());
        tab.host.web(A::Reload { fresh: false });
        tab.title("Step")?;
        forget(&mut tab);
        press(&tab, 2, 60., 60.);
        dropped(&mut tab, 2).context(engine)?;
        quiet(&mut tab, &["Stepped"]);
        // The next document is on its way. This one is still on screen.
        assert!(ask(&mut tab, 3, 0.1, 0.13, vec![])?.hit().is_ok());
        tab.host.web(A::Load(url("slow")));
        thread::sleep(Duration::from_millis(300));
        press(&tab, 3, 60., 60.);
        dropped(&mut tab, 3).context(engine)?;
        tab.title("Slow")?;
        quiet(&mut tab, &["Stepped", "Late click"]);
        // Nobody gave this answer.
        press(&tab, 99, 60., 60.);
        dropped(&mut tab, 99)?;
        quiet(&mut tab, &["Late click"]);
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn input_for_a_frame_that_was_replaced_is_dropped() -> Result<()> {
    let (_other, site) = sites()?;
    for engine in ["Chromium", "Gecko"] {
        let (_data, mut tab) = linked_tab(engine, &format!("{}/guard/swap", site.origin))?;
        tab.title("Swap")?;
        shown(tab.host.as_ref())?;
        thread::sleep(Duration::from_millis(300));
        let (x, y) = (60. / 720., 60. / 460.);
        let Reply::Frame { frame, .. } = ask(&mut tab, 1, x, y, vec![])? else {
            bail!("{engine} found no frame");
        };
        let answer = ask(&mut tab, 2, 0.1, 0.3, vec![frame])?;
        assert!(answer.clone().hit().is_ok(), "{engine}: {answer:?}");
        tab.title("Swapped").context(engine)?;
        press(&tab, 2, 60., 60.);
        dropped(&mut tab, 2).context(engine)?;
        quiet(&mut tab, &["First clicked", "Second clicked"]);
        // A frame that nobody named can't be asked either.
        let nobody = ask(&mut tab, 3, 0.1, 0.3, vec![FrameRef { id: 4000 }])?;
        assert_eq!(nobody.hit(), Err(Reason::Page));
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_click_for_a_frame_never_lands_on_what_lies_over_or_under_it() -> Result<()> {
    let (_other, site) = sites()?;
    for page in ["covered", "tall"] {
        let mut pair = Group::pair(&format!("{}/guard/{page}", site.origin))?;
        let (x, y) = if page == "tall" {
            (60., 20.)
        } else {
            (60., 60.)
        };
        pair.click(x, y)?;
        pair.title_in(0, "Agreed").context(page)?;
        pair.rest(2500)?;
        pair.silent("Bought");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_password_pasted_right_after_tab_stays_in_a_busy_page() -> Result<()> {
    let (_other, site) = sites()?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/guard/busy", site.origin))?;
        pair.change_leader(leader);
        pair.click(60., 60.)?;
        pair.rest(200)?;
        // Faster than the page can handle any of it.
        pair.write("ann")?;
        pair.key(9, "")?;
        pair.stroke(A::Paste("hunter2".into()))?;
        pair.title_in(leader, "User ann 7")?;
        pair.title_in(1 - leader, "User ann 0")?;
        pair.rest(900)?;
        for tab in &pair.tabs {
            assert!(
                !tab.seen
                    .iter()
                    .any(|e| matches!(e, E::Title { title, .. } if title.contains("hunter")))
            );
        }
        pair.silent_in(1 - leader, "User ann 7");
        assert!(pair.replay.kept_private());
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_password_stays_private_while_it_is_shown_or_hidden_in_a_component() -> Result<()> {
    let (_other, site) = sites()?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/guard/shown", site.origin))?;
        pair.change_leader(leader);
        // Both panes show it. The form is still a sign-in.
        pair.click(60., 140.)?;
        pair.title("Visible")?;
        pair.press_alone(60., 60.)?;
        pair.write("abc")?;
        pair.title_in(leader, "Field 3")?;
        pair.rest(200)?;
        pair.silent_in(1 - leader, "Field 1");
        pair.click(60., 220.)?;
        pair.until("Not stopped", |pair| pair.replay.stopped().is_some())?;
        pair.silent("Submitted");

        let mut pair = Group::pair(&format!("{}/guard/closed", site.origin))?;
        pair.change_leader(leader);
        pair.press_alone(60., 60.)?;
        pair.write("abc")?;
        pair.title_in(leader, "Hidden 3")?;
        pair.rest(200)?;
        pair.silent_in(1 - leader, "Hidden 1");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn space_on_the_button_of_a_sign_in_without_a_form_stops() -> Result<()> {
    let (_other, site) = sites()?;
    for leader in 0..2 {
        let mut pair = Group::pair(&format!("{}/guard/sign-in", site.origin))?;
        pair.change_leader(leader);
        pair.press_alone(60., 140.)?;
        pair.write("abc")?;
        pair.title_in(leader, "Typed 3")?;
        pair.key(9, "")?;
        pair.title_in(leader, "Button focused")?;
        pair.key(32, " ")?;
        pair.until("Not stopped", |pair| pair.replay.stopped().is_some())?;
        pair.rest(300)?;
        pair.silent("Submitted");
        pair.silent_in(1 - leader, "Typed 1");
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn typing_stays_in_front_when_an_engine_cannot_check_it() -> Result<()> {
    if !all().contains(&"Ladybird") {
        return Ok(());
    }
    let (_other, site) = sites()?;
    let mut group = Group::new(&format!("{}/guard/order-1", site.origin))?;
    group.title("Order 1")?;
    group.click(60., 140.)?;
    group.write("x")?;
    group.title_in(0, "Note 1 x")?;
    group.rest(400)?;
    for pane in 1..group.tabs.len() {
        group.silent_in(pane, "Note 1 x");
    }
    // Clicks still follow, in both directions.
    for leader in 0..group.tabs.len() {
        group.reload();
        group.title("Order 1")?;
        group.change_leader(leader);
        group.click(60., 60.)?;
        group.title("Deleted 1").context(all()[leader])?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn two_comparisons_in_one_space_keep_their_input_apart() -> Result<()> {
    let (_other, site) = sites()?;
    let url = format!("{}/guard/step", site.origin);
    for engine in all() {
        let mut data = mellow_host::SiteData::default();
        let mut open = || -> Result<Tab> {
            let host = data.compare(engine, url.clone(), Size::new(720, 460))?;
            Ok(Tab { host, seen: vec![] })
        };
        let (mut first, mut second) = (open()?, open()?);
        for tab in [&mut first, &mut second] {
            tab.title("Step")?;
            shown(tab.host.as_ref())?;
        }
        assert!(ask(&mut first, 1, 0.1, 0.13, vec![])?.hit().is_ok());
        // An answer of one view means nothing to another.
        press(&second, 1, 60., 60.);
        dropped(&mut second, 1).context(engine)?;
        quiet(&mut second, &["Stepped"]);
        quiet(&mut first, &["Stepped"]);
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_pane_offers_no_files_and_no_downloads() -> Result<()> {
    let (_other, site) = sites()?;
    let url = format!("{}/guard/files", site.origin);
    for engine in ["Chromium", "Gecko"] {
        let (_data, mut tab) = linked_tab(engine, &url)?;
        tab.title("Files")?;
        shown(tab.host.as_ref())?;
        for y in [60., 140.] {
            tab.seen.retain(|event| *event != E::Refused);
            tab.click_at(60., y, mellow_host::Button::Left);
            tab.wait(|event| {
                assert!(!matches!(event, E::Upload(_) | E::Download(_)), "{event:?}");
                *event == E::Refused
            })
            .with_context(|| format!("{engine} {y}"))?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn a_protected_space_compares_without_any_saved_sign_in() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/remember", site.origin);
    let size = Size::new(720, 460);
    let home = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(home.path(), mellow_model::Id::new_v4())?;
    for engine in ["Chromium", "Gecko"] {
        let mut data = mellow_host::SiteData::saved(store.clone());
        let mut pane = Tab {
            host: data.compare(engine, url.clone(), size)?,
            seen: vec![],
        };
        pane.title("Visit 0 0")?;
        // What the desktop opens for a protected Space.
        assert!(data.for_comparison(true).is_none());
        for _ in 0..2 {
            let host = if engine == "Gecko" {
                mellow_host::browse_gecko(env::var("MELLOW_GECKO")?.into(), url.clone(), size)?
            } else {
                mellow_host::compare_chromium(url.clone(), size, true)?
            };
            assert!(!host.uses_saved_site_data());
            let mut protected = Tab { host, seen: vec![] };
            protected.title("Visit 0 0").context(engine)?;
        }
        pane.host.web(A::Reload { fresh: false });
        pane.title("Visit 1 1").context(engine)?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires Chromium and Gecko"]
fn clearing_the_site_data_of_a_space_ends_its_comparison() -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/remember", site.origin);
    let size = Size::new(720, 460);
    for engine in all() {
        let home = tempfile::tempdir()?;
        let store = mellow_sites::Store::reserve(home.path(), mellow_model::Id::new_v4())?;
        let mut data = mellow_host::SiteData::saved(store.clone());
        let mut pane = Tab {
            host: data.compare(engine, url.clone(), size)?,
            seen: vec![],
        };
        pane.title("Visit 0 0")?;
        // The pane is one of the open pages of this profile.
        let retired = data.retire();
        let start = Instant::now();
        while pane.host.error().is_none() {
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "{engine} stayed open"
            );
            thread::sleep(Duration::from_millis(10));
        }
        drop((pane, retired));
        store.erase()?;
        let store = mellow_sites::Store::reserve(home.path(), mellow_model::Id::new_v4())?;
        let mut data = mellow_host::SiteData::saved(store.clone());
        let mut pane = Tab {
            host: data.compare(engine, url.clone(), size)?,
            seen: vec![],
        };
        pane.title("Visit 0 0").context(engine)?;
        drop((pane, data));
        store.erase()?;
    }
    Ok(())
}
