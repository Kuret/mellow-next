use super::*;

pub const ENTRY: &[u8] = br#"<!doctype html><meta charset=utf-8>
<title>Editor</title>
<style>body{margin:0;background:#1470d0}input,button{box-sizing:border-box;display:block;width:220px;height:50px}</style>
<input autofocus oninput="if (!this.dataset.edited) {this.dataset.edited=1;history.pushState(null,'','/draft?step=2')};document.title='Draft '+this.value">
<button onclick="history.replaceState(null,'','/draft#review');document.title='Review '+document.querySelector('input').value">Review</button>
<form method=post action="/private-form"><button>Submit</button></form>
<button onclick="history.back()">Back to draft</button>
<script>history.replaceState(null,'','/compose')</script>"#;
pub const RECEIPT: &[u8] = br#"<!doctype html><title>Posted</title>
<style>body{margin:0;background:#b3ca81}button{width:200px;height:50px}</style>
<button onclick="history.pushState(null,'','/private-path');document.title='Hidden'">Continue</button>
<button style="display:block" onclick="history.back()">Back to receipt</button>"#;

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_history() -> Result<()> {
    check(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_history() -> Result<()> {
    check(Tab::gecko)
}

fn check(open: fn(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    let at = |path: &str| format!("{}{path}", site.origin);
    let mut tab = open(&at("/editor"))?;
    // The inline rewrite may beat Gecko's async method query. Either the original
    // GET or its final path must establish a public, full document first.
    tab.wait(|e| matches!(e, E::Address {url, share:true, ..} if url == &at("/compose")))?;
    tab.title("Editor")?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.host.web(A::Text("x".into()));
    tab.wait(|e| matches!(e, E::Edited))?;
    tab.wait(|e| matches!(e,E::Address{url,share:true,same_document:true} if url == &at("/draft?step=2")))?;
    tab.title("Draft x")?;
    tab.click(75.);
    tab.wait(|e| matches!(e,E::Address{url,share:true,same_document:true} if url == &at("/draft#review")))?;
    tab.title("Review x")?;
    tab.click(175.);
    tab.wait(
        |e| matches!(e,E::Address{url,share:true,same_document:true} if url == &at("/compose")),
    )?;
    tab.click(125.);
    tab.wait(|e| matches!(e,E::Address{url,share:false,same_document:false} if url == &at("/private-form")))?;
    tab.title("Posted")?;
    tab.painted([129, 202, 179, 255])?;
    tab.click(25.);
    tab.wait(|e| matches!(e,E::Address{url,share:false,same_document:true} if url == &at("/private-path")))?;
    tab.title("Hidden")?;
    tab.click(75.);
    tab.wait(
        |e| matches!(e,E::Address{url,share:false,same_document:true} if url==&at("/private-form")),
    )?;
    ensure!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Address {url, share:true,..} if url.contains("/private-")))
    );
    Ok(())
}
