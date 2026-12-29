use super::*;
use mellow_surface::{PageNode as N, PageRole as R};

pub const PAGE: &[u8] = include_bytes!("reader.html");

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

pub(super) fn check(open: impl FnOnce(&str) -> Result<Tab>) -> Result<()> {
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
    let button = std::cell::Cell::new(0);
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
        if let Some(node) = doc
            .nodes
            .iter()
            .find(|n| n.role == R::Button && n.can_activate())
        {
            button.set(node.id);
        }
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
    assert_ne!(button.get(), 0);
    tab.host.web(A::Assist {
        generation: 33,
        id: button.get(),
        activate: true,
    });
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
    let checkbox = std::cell::Cell::new(0);
    tab.host.web(A::Accessibility(34));
    tab.wait(|e| {
        if let E::Accessibility(doc) = e
            && doc.generation == 34
        {
            if let Some(node) = doc
                .nodes
                .iter()
                .find(|n| n.role == R::CheckBox && n.can_focus())
            {
                checkbox.set(node.id);
            }
            return doc
                .nodes
                .iter()
                .any(|n| n.label == "Another island" && n.flags & N::FOCUSED != 0);
        }
        false
    })?;
    assert_ne!(checkbox.get(), 0);
    let request = |generation, activate| A::Assist {
        generation,
        id: checkbox.get(),
        activate,
    };
    tab.host.web(request(33, false));
    tab.host.web(request(34, true));
    thread::sleep(Duration::from_millis(170));
    assert!(!tab.host.events().iter().any(|e| matches!(e,E::Accessibility(doc)
            if doc.nodes.iter().any(|n| n.id==checkbox.get() && n.flags & (N::CHECKED|N::FOCUSED)!=N::CHECKED))));
    tab.host.web(request(34, false));
    tab.wait(|e| matches!(e,E::Accessibility(doc)
            if doc.nodes.iter().any(|n| n.id==checkbox.get() && n.flags & N::CHECKED!=0 && n.can_activate())))?;
    tab.host.web(request(34, true));
    tab.wait(|e| {
        matches!(e,E::Accessibility(doc)
            if doc.nodes.iter().any(|n| n.id==checkbox.get() && n.flags & N::CHECKED==0))
    })?;

    tab.host.web(A::Accessibility(0));
    tab.host
        .web(A::Load(format!("{}/long-reader", site.origin)));
    tab.title("Gazetteer")?;
    tab.host.web(A::Accessibility(35));
    tab.wait(|e| {
        matches!(e,E::Accessibility(doc) if doc.generation==35 && doc.truncated &&
        doc.nodes.iter().any(|n| n.label=="Last entry" && n.can_activate()))
    })?;
    Ok(())
}
