use super::*;

pub(super) const LAGGED_FIELDS: &str = r#"<!doctype html><meta charset=utf-8><title>Fields</title>
<style>body{margin:0;background:#1470d0}input{display:block;width:200px;height:50px;box-sizing:border-box}</style>
<input id=one><input id=two><input id=disabled disabled>
<script>
    function busy(ms) {
        const deadline = performance.now() + ms;
        while (performance.now() < deadline) {}
    }
    if (location.pathname === '/lagged-fields') onmousemove = () => busy(85);
    if (location.pathname === '/key-fields') onkeydown = () => busy(85);
    if (location.pathname === '/slow-keys') addEventListener("keydown", () => busy(1050), {once:true});
    if (location.pathname === '/file-fields') {
        const link = document.createElement('a');
        link.href = '/download';
        link.download = 'sample';
        link.style.cssText = "display:block;height:50px;width:200px";
        link.textContent = 'Save file';
        disabled.replaceWith(link);
        // Keep the new click outstanding while the old request reports
        // network progress to the parent process.
        link.onclick = () => setTimeout(() => busy(150), 0);
        two.onpointerdown = () => busy(80);
    }
    if (location.pathname === '/busy-fields') {
        one.focus();
        two.onpointerdown = () => {
            two.dispatchEvent(new PointerEvent("pointerup", {bubbles:true, pointerType:"mouse", button:0}));
            busy(1050);
        };
        two.onclick = () => document.title = 'Settled';
    }
    top.document.title = "Fields";
    oninput = () => top.document.title = one.value + '/' + two.value;
</script>"#;

pub(super) fn type_between_fields(path: &str, launch: fn(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let mut tab = launch(&format!("{}/{path}", a.origin))?;
    tab.host.web(A::Focus(true));
    tab.title("Fields")?;
    // An iframe can leave a scrollbar over the corner pixel.
    tab.paint(|f| f.pixels[(720 * 190 + 350) * 4..][..4] == [208, 112, 20, 255])?;
    for _ in 0..5 {
        tab.click(25.);
        tab.host.web(A::Text("á".into()));
        tab.click(75.);
        tab.host.web(A::Paste("雪".into()));
    }
    tab.title("ááááá/雪雪雪雪雪")?;
    Ok(())
}

#[test]
#[ignore = "requires Chromium"]
fn browser_queued_clicks_precede_edits() -> Result<()> {
    type_between_fields("lagged-fields", Tab::open)?;
    type_between_fields("fields-frame", Tab::open)
}
#[test]
#[ignore = "requires Gecko"]
fn gecko_queued_clicks_precede_edits() -> Result<()> {
    type_between_fields("lagged-fields", Tab::gecko)?;
    type_between_fields("fields-frame", Tab::gecko)
}

fn gecko(path: &str) -> Result<(Site, Tab)> {
    let a = Site::new(String::new())?;
    let mut tab = Tab::gecko(&format!("{}/{path}", a.origin))?;
    tab.host.web(A::Focus(true));
    tab.title("Fields")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    Ok((a, tab))
}

#[test]
#[ignore = "requires Gecko"]
fn gecko_keyboard_focus_precedes_paste() -> Result<()> {
    let (_site, mut tab) = gecko("key-fields")?;
    tab.click(25.);
    tab.type_key(65, 0, "a");
    tab.type_key(66, 0, "b");
    tab.key(9);
    tab.host.web(A::Paste("two".into()));
    tab.title("ab/two")?;
    tab.type_key(67, 0, "c");
    tab.click(25.);
    tab.host.web(A::Text("á".into()));
    // The test clicks inside the first input, so either caret position
    // beside the second letter is fine. Never put the c in that input.
    tab.wait(|e| {
        matches!(e, E::Title{title,..} if title.ends_with("/twoc") && title.contains('á') && title.replace('á', "")=="ab/twoc")
    })?;
    Ok(())
}

#[test]
#[ignore = "requires Gecko"]
fn gecko_late_press_discards_paste() -> Result<()> {
    let (_site, mut tab) = gecko("busy-fields")?;
    tab.click(75.);
    tab.host.web(A::Paste("must stay local".into()));
    tab.wait(|e| *e == E::InputInterrupted)?;
    // The real release still reaches the page. A late or page-generated
    // release cannot authorize a previously queued edit.
    tab.title("Settled")?;
    tab.host.web(A::Text("still blocked".into()));
    tab.click(25.);
    tab.host.web(A::Text("safe".into()));
    tab.title("safe/")?;
    Ok(())
}

#[test]
#[ignore = "requires Gecko"]
fn gecko_late_key_requires_a_fresh_click() -> Result<()> {
    let (_site, mut tab) = gecko("slow-keys")?;
    tab.click(25.);
    tab.type_key(65, 0, "a");
    tab.click(75.);
    tab.wait(|e| *e == E::InputInterrupted)?;
    tab.title("a/")?;
    tab.host.web(A::Paste("must stay local".into()));
    tab.type_key(66, 0, "b");
    tab.click(75.);
    tab.host.web(A::Text("safe".into()));
    tab.title("a/safe")?;
    Ok(())
}
#[test]
#[ignore = "requires Gecko"]
fn gecko_keeps_edits_on_the_current_page_after_a_refused_download() -> Result<()> {
    let (site, mut tab) = gecko("file-fields")?;
    tab.click(25.);
    tab.host.web(A::Text("first".into()));
    tab.title("first/")?;
    tab.click(125.);
    tab.wait(|e| matches!(e, E::Refused))?;
    tab.click(75.);
    tab.host.web(A::Text("second".into()));
    tab.title("first/second")?;

    // A real navigation still clears outstanding edits. The destination
    // has an autofocus field that must receive only the new keystrokes.
    tab.click(75.);
    tab.host.web(A::Text("old".into()));
    let next = format!("{}/", site.origin);
    tab.host.web(A::Load(next.clone()));
    tab.address(&next, true)?;
    tab.title("Seabirds")?;
    tab.click(25.);
    tab.host.web(A::Text("fresh".into()));
    tab.title("Typed fresh")?;
    Ok(())
}
