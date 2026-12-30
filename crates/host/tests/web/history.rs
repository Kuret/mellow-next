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

pub(super) fn check(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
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
pub const REDIRECT_FORM: &[u8] = br#"<!doctype html><title>Submit test</title>
<style>body{margin:0;background:#1470d0}button{width:200px;height:50px}</style>
<form method=post action="/accept"><button>Submit</button></form>"#;
pub const REDIRECT_RECEIPT: &[u8] = br#"<!doctype html><title>Receipt</title>
<style>body{margin:0;background:#b3ca81}button,a{display:block;width:200px;height:50px}</style>
<button onclick="if(location.pathname=='/private-review'){history.replaceState(null,'','/private-step')}
else{history.pushState(null,'','/private-review');document.title='Review'}">Review</button>
<a href="/follow">Next</a>
<button onclick="window.name='refreshing';location.reload()">Reload</button>
<script>
  if (window.name === 'refreshing') {
    window.name = '';
    addEventListener('pageshow', () => document.body.style.background = 'rgb(216, 163, 97)');
  }
</script>"#;

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_post_redirect() -> Result<()> {
    post_redirect(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_post_redirect() -> Result<()> {
    post_redirect(Tab::gecko)
}

pub(super) fn post_redirect(open: impl Fn(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    check_refresh(open(&format!("{}/submit-test", site.origin))?, &site)?;
    for different_origin in [false, true] {
        let target = Site::new(String::new())?;
        let source = Site::new(target.origin.clone())?;
        let entry = if different_origin { &source } else { &target };
        check_redirect(
            open(&format!("{}/submit-test", entry.origin))?,
            entry,
            &target,
        )?;
    }
    Ok(())
}

fn check_refresh(mut tab: Tab, target: &Site) -> Result<()> {
    let at = |path: &str| format!("{}{path}", target.origin);
    tab.title("Submit test")?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.title("Receipt")?;
    tab.address(&at("/private-receipt"), false)?;
    tab.painted([129, 202, 179, 255])?;
    // The receipt can reload itself without an ordinary link or a new
    // user-entered address. The response to a 303 is already a GET.
    tab.seen.clear();
    tab.click(125.);
    tab.wait(
        |e| matches!(e,E::Address {url, share:false, same_document:false} if url == &at("/private-receipt")),
    )?;
    tab.title("Receipt")?;
    // The title and URL repeat. Don't click Review on a queued frame
    // left over from before Reload, when the old page is no longer live.
    tab.painted([97, 163, 216, 255])?;
    tab.click(25.);
    tab.wait(|e| matches!(e,E::Address {url, share:false, same_document:true} if url == &at("/private-review")))?;
    tab.click(75.);
    tab.address(&at("/public-landing"), true)?;
    ensure!(
        !tab.seen
            .iter()
            .any(|e| matches!(e,E::Address {url,share:true,..} if url.contains("/private-")))
    );
    Ok(())
}

fn check_redirect(mut tab: Tab, entry: &Site, target: &Site) -> Result<()> {
    let at = |path: &str| format!("{}{path}", target.origin);
    tab.title("Submit test")?;
    tab.address(&format!("{}/submit-test", entry.origin), true)?;
    tab.painted([208, 112, 20, 255])?;
    tab.click(25.);
    tab.title("Receipt")?;
    tab.painted([129, 202, 179, 255])?;
    tab.click(25.);
    tab.title("Review")?;
    tab.click(75.);
    tab.title("Public landing")?;
    tab.address(&at("/public-landing"), true)?;
    for (path, same) in [("/private-receipt", false), ("/private-review", true)] {
        ensure!(
            tab.seen.iter().any(|e| matches!(e, E::Address {url, share:false, same_document} if url == &at(path) && *same_document == same)),
            "Form result {path} was missing or shared (cross-origin = {}). Events {:#?}", entry.origin != target.origin, tab.seen
        );
    }
    tab.host.web(A::Back);
    tab.wait(|e| matches!(e,E::Address{url,share:false,same_document:false} if url == &at("/private-review")))?;
    tab.host.web(A::Forward);
    tab.address(&at("/public-landing"), true)?;
    ensure!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Address {url, share:true, ..} if url.contains("/private-")))
    );
    // An intentional GET to the receipt address must not make the older
    // history entry with that URL public. Restore both entries in turn.
    tab.seen.clear();
    let duplicate = at("/private-review");
    let landing = at("/public-landing");
    tab.host.web(A::Load(duplicate.clone()));
    tab.address(&duplicate, true)?;
    tab.title("Separate visit")?;
    for (action, expected, share) in [
        (A::Back, &landing, true),
        (A::Back, &duplicate, false),
        (A::Forward, &landing, true),
        (A::Forward, &duplicate, true),
    ] {
        tab.seen.clear();
        tab.host.web(action);
        tab.wait(
            |e| matches!(e, E::Address {url, share: ok, same_document:false} if url == expected && share == *ok),
        )?;
        if !share {
            tab.painted([129, 202, 179, 255])?;
            tab.click(25.);
            tab.wait(|e| matches!(e, E::Address {url, share:false, same_document:true} if url == &at("/private-step")))?;
        }
        ensure!(!tab.seen.iter().any(
            |e| matches!(e, E::Address {url, share: ok, ..} if url == expected && share != *ok)
        ));
    }
    Ok(())
}

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_address_bar_history() -> Result<()> {
    address_bar_history(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_address_bar_history() -> Result<()> {
    address_bar_history(Tab::gecko)
}

pub(super) fn address_bar_history(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    let a = Site::new(String::new())?;
    let b = Site::new(String::new())?;
    let first = format!("{}/corner", a.origin);
    let next = format!("{}/second", a.origin);
    let last = format!("{}/corner", b.origin);
    let mut tab = open(&first)?;
    tab.address(&first, true)?;
    tab.title("Corner")?;
    // The person used Finder, without ever clicking or typing in content.
    for (url, title) in [(&next, "Cliffs"), (&last, "Corner")] {
        tab.host.web(A::Load(url.clone()));
        tab.address(url, true)?;
        tab.title(title)?;
    }
    for (action, url) in [
        (A::Back, &next),
        (A::Back, &first),
        (A::Forward, &next),
        (A::Forward, &last),
    ] {
        tab.host.web(action);
        tab.address(url, true)?;
    }
    Ok(())
}
#[test]
#[ignore = "Requires the CEF helper"]
fn browser_history_while_loading() -> Result<()> {
    while_loading(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_history_while_loading() -> Result<()> {
    while_loading(Tab::gecko)
}

pub(super) fn while_loading(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    let first = format!("{}/corner", site.origin);
    let next = format!("{}/stream-page", site.origin);
    let mut tab = open(&first)?;
    tab.address(&first, true)?;
    tab.title("Corner")?;
    tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
    tab.host.web(A::Load(next.clone()));
    tab.address(&next, true)?;
    tab.title("Streaming")?;
    tab.wait(|e| {
        matches!(
            e,
            E::Loading {
                running: true,
                back: true,
                forward: false
            }
        )
    })?;
    tab.seen.clear();
    tab.host.web(A::Back);
    tab.address(&first, true)?;
    tab.title("Corner")?;
    tab.host.web(A::Forward);
    tab.address(&next, true)?;
    tab.title("Streaming")?;
    Ok(())
}
// Drive the same pages as Mellow Checks. The separate mobile trials also
// verify the address and its revision in the browser model after each load.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires the CEF helper"]
async fn browser_form_check() -> Result<()> {
    form_check(Tab::open).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
async fn gecko_form_check() -> Result<()> {
    form_check(Tab::gecko).await
}

pub(super) async fn form_check(open: impl Fn(&str) -> Result<Tab>) -> Result<()> {
    use mellow_probe::{FormResult::*, Probe};
    let site = Probe::start().await?;
    let (id, entry) = site.form_page();
    let tab = open(&entry)?;
    let mut published = entry.clone();
    let mut changed = None;
    for (name, expected_share, expected_stage) in [
        ("entry", true, Submitting),
        ("receipt", false, Reviewing),
        ("receipt", false, Reviewing),
        ("review", false, Following),
        ("done", true, History),
        ("review", true, History),
        ("done", true, History),
        ("review", false, History),
        ("restored", false, History),
        ("done", true, History),
        ("review", true, Passed),
    ] {
        let expected = entry.replace("/entry", &format!("/{name}"));
        let start = Instant::now();
        loop {
            let mut observed = false;
            for event in tab.host.events() {
                let E::Address { url, share, .. } = event else {
                    ensure!(
                        !matches!(event, E::Failure { .. } | E::Refused),
                        "Form check failed before {name}"
                    );
                    continue;
                };
                if share && published != url {
                    changed = Some(mellow_model::Id::new_v4());
                    published.clone_from(&url);
                }
                let stage = site.sample_form(id, &url, share, &published, changed);
                ensure!(
                    !matches!(stage, SharedResult | Invalid),
                    "Unexpected {stage:?} at {name}"
                );
                if url == expected && share == expected_share && stage == expected_stage {
                    observed = true;
                }
            }
            if observed {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "Timed out waiting for {name} ({expected_stage:?}, share={expected_share})"
            );
            thread::sleep(Duration::from_millis(8));
        }
    }
    Ok(())
}

pub const BFCACHE_FORM: &[u8] = br#"<!doctype html><meta charset=utf-8>
<title>Form ready</title>
<style>body{margin:0;background:#1470d0}input,a{box-sizing:border-box;display:block;width:220px;height:50px;margin:0}</style>
<input id=field type=text><a href="/bfcache-clean">Clean</a>
<script>
  let restores = 0;
  field.oninput = e => { if (e.isTrusted) document.title = "Form edited" };
  field.dispatchEvent(new Event("input", { bubbles: true }));
  addEventListener("pageshow", e => {
    if (e.persisted) document.title = "Restored " + ++restores + (field.value ? " draft" : " empty");
  });
</script>"#;

pub const BFCACHE_CLEAN: &[u8] = br#"<!doctype html><title>Clean ready</title>
<style>body{background:#b3ca81}</style>"#;

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_bfcache_edited() -> Result<()> {
    restored_draft(Tab::gecko)
}

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_bfcache_edited() -> Result<()> {
    restored_draft(Tab::open)
}

pub(super) fn restored_draft(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
    const SAMPLE: &str = "ridge-7391";
    let site = Site::new(String::new())?;
    let form = format!("{}/bfcache-form", site.origin);
    let clean = format!("{}/bfcache-clean", site.origin);
    let mut tab = open(&form)?;

    // Read the stream in order. A dirty flag before Address is cleared by
    // the commit, even if both events arrived in the same batch.
    let loaded = |tab: &mut Tab, url: &str, title: &str, edited: bool| -> Result<()> {
        let start = Instant::now();
        let mut committed = false;
        let mut titled = false;
        let mut marked = false;
        loop {
            for event in tab.host.events() {
                ensure!(!format!("{event:?}").contains(SAMPLE));
                match event {
                    E::Address {
                        url: at,
                        share: true,
                        same_document: false,
                    } if at == url => {
                        committed = true;
                        marked = false;
                    }
                    E::Edited if committed => marked = true,
                    E::Edited if url == form => bail!("Edit arrived before the form's address"),
                    E::Title {
                        url: at,
                        title: text,
                    } if at == url && text == title => titled = true,
                    _ => {}
                }
            }
            ensure!(!marked || edited, "Unexpected edit at {title}");
            if committed && titled && marked == edited {
                return tab.painted(if url == form {
                    [208, 112, 20, 255]
                } else {
                    [129, 202, 179, 255]
                });
            }
            if let Some(reason) = tab.host.error() {
                bail!("{reason}")
            }
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "Waiting for {title}: committed={committed} titled={titled} edited={marked}"
            );
            thread::sleep(Duration::from_millis(8));
        }
    };
    loaded(&mut tab, &form, "Form ready", false)?;
    for (title, edited) in [("Restored 1 empty", false), ("Restored 2 draft", true)] {
        if edited {
            tab.click(25.);
            tab.host.web(A::Text(SAMPLE.into()));
            tab.wait(|e| matches!(e, E::Edited))?;
            tab.title("Form edited")?;
            ensure!(!format!("{:?}", tab.seen).contains(SAMPLE));
        }
        tab.click(75.);
        loaded(&mut tab, &clean, "Clean ready", false)?;
        tab.host.web(A::Back);
        loaded(&mut tab, &form, title, edited)?;
    }
    Ok(())
}
