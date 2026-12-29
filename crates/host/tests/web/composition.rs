use super::*;

// A plain input checks native composition events, including the value a
// site sees before commit. No access to the page from the test process.
pub const EDITOR: &[u8] = br#"<!doctype html><meta charset=utf-8><title>Preedit</title>
<style>body{margin:0;background:#1470d0}input{display:block;width:360px;height:48px}</style>
<input autofocus id=note><input id=second>
<button id=grow style="position:absolute;top:125px;width:200px;height:40px">More rows</button>
<ol id=rows style="position:absolute;top:600px"></ol>
<script>
let starts=0, ends=0;
grow.onclick = () => {
    const fragment = document.createDocumentFragment();
    for (let i=0; i<4000; ++i) {
        const row = document.createElement("li");
        row.textContent = "Local document, row " + i;
        fragment.appendChild(row);
    }
    rows.replaceChildren(fragment);
    note.value = "";
    requestAnimationFrame(() => requestAnimationFrame(() => document.title = "Rows ready"));
};
note.onclick = () => document.title = "First field";
second.onclick = () => document.title = "Second field";
let moved = false;
let destination;
function switchField(back = false) {
    second.value = "";
    second.focus();
    if (back) {
        note.focus();
        note.value = "";
    }
    destination = back ? note : second;
    moved = true;
    document.title = "Focus moved";
}
note.addEventListener("compositionupdate", event => {
    if (event.data === "jump") setTimeout(switchField, 0);
    if (event.data === "return") setTimeout(() => switchField(true), 0);
    if (event.data === "now") switchField();
});
note.addEventListener("input", () => {
    if (note.value === "otp" && !moved) switchField();
});
function report() {
    if (moved) {
        if (destination.value) document.title = "Next " + destination.value;
        return;
    }
    document.title = starts + '/' + ends + ':' + note.value + '/' + second.value;
}
note.addEventListener("compositionstart", () => ++starts);
note.addEventListener("compositionend", () => { ++ends; setTimeout(report, 0) });
oninput = report;
</script>"#;

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_composition() -> Result<()> {
    check(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_composition() -> Result<()> {
    check(Tab::gecko)
}

pub(super) fn check(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    let url = format!("{}/ime", site.origin);
    let mut tab = open(&url)?;
    tab.title("Preedit")?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.title("First field")?;
    let preedit = |text: &str, start, end, initial| A::Compose {
        text: text.into(),
        start,
        end,
        initial,
    };
    tab.host.web(preedit("に", 1, 1, true));
    tab.title("1/0:に/")?;
    tab.wait(|e| matches!(e, E::Edited))?;
    tab.wait(|e| matches!(e, E::CompositionBounds {x, y, height} if *x < 100 && *y < 50 && (1..=48).contains(height)))?;
    tab.host.web(preedit("にほん🗾", 0, 3, false));
    tab.title("1/0:にほん🗾/")?;
    tab.host.web(A::CommitComposition("日本".into()));
    tab.title("1/1:日本/")?;
    tab.host.web(preedit("や", 1, 1, true));
    tab.title("2/1:日本や/")?;
    tab.host.web(A::CancelComposition);
    tab.title("2/2:日本/")?;
    tab.host.web(preedit("語", 1, 1, true));
    tab.title("3/2:日本語/")?;
    tab.host.web(A::FinishComposition);
    tab.title("3/3:日本語/")?;

    // Late updates after a blur or another click are neither new
    // transactions nor keystrokes for the next field.
    tab.host.web(preedit("あ", 1, 1, true));
    tab.title("4/3:日本語あ/")?;
    tab.host.web(A::Focus(false));
    tab.title("4/4:日本語/")?;
    tab.host.web(A::Focus(true));
    tab.click(74.);
    tab.title("Second field")?;
    tab.host.web(preedit("late", 4, 4, false));
    tab.host.web(A::CommitComposition("late".into()));
    tab.host.web(A::Text("!".into()));
    tab.title("4/4:日本語/!")?;

    tab.click(25.);
    tab.title("First field")?;
    tab.host.web(preedit("jump", 4, 4, true));
    tab.title("Focus moved")?;
    tab.host.web(A::CommitComposition("late".into()));
    tab.host.web(A::Text("ok".into()));
    tab.title("Next ok")?;
    Ok(())
}

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_focus_during_composition() -> Result<()> {
    change_focus(Tab::open, "otp")?;
    change_focus(Tab::open, "now")
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_focus_during_composition() -> Result<()> {
    change_focus(Tab::gecko, "otp")?;
    change_focus(Tab::gecko, "now")
}

pub(super) fn change_focus(open: impl FnOnce(&str) -> Result<Tab>, candidate: &str) -> Result<()> {
    let mut tab = move_focus(open, candidate)?;
    tab.title("Next ok")
}

pub(super) fn move_focus(open: impl FnOnce(&str) -> Result<Tab>, candidate: &str) -> Result<Tab> {
    let a = Site::new(String::new())?;
    let mut tab = open(&format!("{}/ime", a.origin))?;
    tab.title("Preedit")?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.title("First field")?;
    // The IME flushed a new candidate and its commit in one transaction.
    // The site moves focus during compositionupdate or input.
    tab.host.web(A::Compose {
        text: candidate.into(),
        start: 3,
        end: 3,
        initial: true,
    });
    tab.host.web(A::CommitComposition("late".into()));
    tab.wait(
        |e| matches!(e,E::Title {title,..} if title=="Focus moved" || title.starts_with("Next ")),
    )?;
    tab.host.web(A::Text("ok".into()));
    Ok(tab)
}

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_burst_composition() -> Result<()> {
    burst(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_burst_composition() -> Result<()> {
    burst(Tab::gecko)
}

pub(super) fn burst(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = open(&format!("{}/ime", a.origin))?;
    tab.title("Preedit")?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.title("First field")?;
    for (begin, update, conversion) in [("に", "にほん", "日本"), ("ご", "ご", "語")] {
        for (text, initial) in [(begin, true), (update, false)] {
            let at = text.encode_utf16().count() as u32;
            tab.host.web(A::Compose {
                text: text.into(),
                start: at,
                end: at,
                initial,
            });
        }
        tab.host.web(A::CommitComposition(conversion.into()));
    }
    tab.host.web(A::Text("!".into()));
    tab.wait(|e| matches!(e,E::Title {title,..} if title.ends_with(":日本語!/")))?;
    ensure!(!tab.seen.contains(&E::InputInterrupted));
    Ok(())
}
