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
