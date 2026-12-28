use super::*;
use mellow_surface::{PageNode as N, PageRole as R};

pub const PAGE: &[u8] = br#"<!doctype html><meta charset=utf-8><title>Field notes</title>
<style>input{display:block}</style>
<main><h2>Azores</h2><p>West of Pico</p>
<button autofocus onclick="this.textContent='Saved locally'; document.title='Saved'">Save marker</button>
<a href="/target">Another island</a>
<input type=checkbox aria-label="Public" checked>
<input aria-label="Name" value="DoNotReadThis">
<input type=password aria-label="Passphrase" value="DoNotReadThis">
<div contenteditable aria-label="Editor">DoNotReadThis</div>
<span aria-hidden=true>DoNotReadThis</span><button hidden>DoNotReadThis</button>
</main>"#;

#[test]
#[ignore = "Requires the CEF helper"]
fn browser_accessibility() -> Result<()> {
    check(Tab::open)
}

#[test]
#[ignore = "Requires a Gecko build with the Mellow chrome module"]
fn gecko_accessibility() -> Result<()> {
    check(Tab::gecko)
}

fn check(open: fn(&str) -> Result<Tab>) -> Result<()> {
    let site = Site::new(String::new())?;
    let mut tab = open(&format!("{}/reader", site.origin))?;
    tab.title("Field notes")?;
    tab.host.web(A::Focus(true));
    thread::sleep(Duration::from_millis(180));
    assert!(
        !tab.host
            .events()
            .into_iter()
            .chain(tab.seen.iter().cloned())
            .any(|e| matches!(e, E::Accessibility(_)))
    );
    tab.host.web(A::Accessibility(33));
    tab.wait(|e| {
        let E::Accessibility(doc) = e else {
            return false;
        };
        assert!(
            !doc.nodes.iter().any(|n| n.label.contains("DoNotReadThis")),
            "{doc:?}"
        );
        let find = |role: R, name: &str, flag: u16| {
            doc.nodes
                .iter()
                .any(|n| n.role == role && n.label == name && n.flags & flag == flag)
        };
        doc.generation == 33
            && !doc.truncated
            && doc
                .nodes
                .iter()
                .any(|n| n.role == R::Heading && n.label == "Azores" && n.level == 2)
            && find(R::Text, "West of Pico", 0)
            && find(R::Link, "Another island", 0)
            && find(R::Button, "Save marker", N::FOCUSED)
            && find(R::CheckBox, "Public", N::CHECKED)
            && find(R::TextField, "Name", 0)
            && find(R::Password, "Passphrase", 0)
    })?;
    for down in [true, false] {
        tab.host.web(A::Key {
            code: 13,
            modifiers: 0,
            text: "\r".into(),
            down,
        });
    }
    tab.title("Saved")?;
    tab.wait(|e| matches!(e, E::Accessibility(doc)
        if doc.nodes.iter().any(|n| n.label=="Saved locally") && doc.nodes.iter().all(|n| n.label!="Save marker")))?;
    tab.host.web(A::Accessibility(0));
    thread::sleep(Duration::from_millis(150));
    tab.host.events();
    tab.key(9);
    thread::sleep(Duration::from_millis(220));
    assert!(
        !tab.host
            .events()
            .iter()
            .any(|e| matches!(e, E::Accessibility(_)))
    );
    tab.host.web(A::Accessibility(34));
    tab.wait(|e| matches!(e, E::Accessibility(doc)
        if doc.generation==34 && doc.nodes.iter().any(|n| n.label=="Another island" && n.flags & N::FOCUSED != 0)))?;
    Ok(())
}
