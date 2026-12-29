//! Real, local document prompts. Only the controlling view receives a
//! callback. The answer remains in the document and never becomes a URL.
use super::*;
use mellow_host::{DialogEvent as Event, DialogKind, DialogReply, PageDialog, SiteData};

pub(super) const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Prompts</title>
<style>body{margin:0;background:#1470d0}button{display:block;width:240px;height:50px}</style>
<button onclick="alert('Saved.\nClouds at dusk');document.title='Alert returned'">Alert</button>
<button onclick="document.title=confirm('Change route?')?'Accepted':'Declined'">Confirm</button>
<button onclick="let v=prompt('Name this place','Loch');document.title=v===null?'Canceled':v===''?'Empty':v==='Düne 💧'?'Matched':'Other'">Name</button>
<button onclick="confirm('Now?');alert('Again?');document.title='Chain ended'">Loop</button>
<button onclick="alert('x'.repeat(5000));document.title='Too long'">Oversized</button>
<button onclick="document.title='Ready'">Independent</button>
<button onclick="alert('bad\u202eabc');document.title='Filtered'">Direction</button>
<script>
  let typed = '';
  onkeydown = e => {
    if (e.key === 'p') document.title = prompt('Name this place') ?? 'Dismissed';
    if (e.key === 's' || e.key === 't') document.title = 'Typed ' + (typed += e.key);
  };
</script>
"#;

#[track_caller]
fn ask(page: &mut Tab, at: f64, kind: DialogKind, source: &str) -> Result<PageDialog> {
    page.click(at);
    question(page, kind, source)
}

fn question(page: &mut Tab, kind: DialogKind, source: &str) -> Result<PageDialog> {
    let next = std::cell::RefCell::new(None);
    page.wait(|event| match event {
        E::Dialog(Event::Show(dialog)) => {
            *next.borrow_mut() = Some(dialog.clone());
            true
        }
        _ => false,
    })?;
    let item = next.into_inner().unwrap();
    assert_eq!(item.kind, kind);
    assert_eq!(item.origin, source);
    Ok(item)
}

fn answer(page: &mut Tab, dialog: &PageDialog, value: Option<&str>, expected: &str) -> Result<()> {
    let reply = DialogReply {
        id: dialog.id,
        value: value.map(str::to_owned),
    };
    assert!(page.host.answer_dialog(reply.clone()));
    assert!(!page.host.answer_dialog(reply));
    page.wait(|e| matches!(e,E::Dialog(Event::Closed(id)) if *id==dialog.id))?;
    page.title(expected)
}

fn exercise(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
    single: fn(&str) -> Result<Tab>,
) -> Result<()> {
    let other = Site::new(String::new())?;
    let site = Site::new(other.origin.clone())?;
    let url = format!("{}/dialogs", site.origin);
    let mut profile = SiteData::default();
    let mut open = || -> Result<Tab> {
        let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Prompts")?;
        tab.address(&url, true)?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        Ok(tab)
    };

    let mut left = open()?;
    let mut right = open()?;
    let alert = ask(&mut left, 22., DialogKind::Alert, &site.origin)?;
    assert_eq!(alert.message, "Saved.\nClouds at dusk");
    assert_eq!(alert.initial, "");
    assert!(!right.host.answer_dialog(DialogReply::dismiss(alert.id)));
    right.click(275.);
    right.title("Ready")?;
    answer(&mut left, &alert, Some(""), "Alert returned")?;

    for (response, title) in [(None, "Declined"), (Some(""), "Accepted")] {
        let confirm = ask(&mut left, 74., DialogKind::Confirm, &site.origin)?;
        assert_eq!(confirm.message, "Change route?");
        assert!(confirm.id > alert.id);
        assert!(!left.host.answer_dialog(DialogReply::dismiss(alert.id)));
        assert!(!left.host.answer_dialog(DialogReply {
            id: confirm.id,
            value: Some("not a choice".into())
        }));
        answer(&mut left, &confirm, response, title)?;
    }
    for (value, title) in [
        (Some("Düne 💧"), "Matched"),
        (None, "Canceled"),
        (Some(""), "Empty"),
    ] {
        let prompt = ask(&mut left, 124., DialogKind::Prompt, &site.origin)?;
        assert_eq!(prompt.message, "Name this place");
        assert_eq!(prompt.initial, "Loch");
        answer(&mut left, &prompt, value, title)?;
    }
    let repeat = ask(&mut left, 175., DialogKind::Confirm, &site.origin)?;
    answer(&mut left, &repeat, None, "Chain ended")?;
    left.click(225.);
    left.title("Too long")?;
    left.click(325.);
    left.title("Filtered")?;
    assert!(
        !left
            .seen
            .iter()
            .any(|e| matches!(e, E::Dialog(_) | E::Address { .. } | E::Open { .. }))
    );

    let prompt = ask(&mut left, 125., DialogKind::Prompt, &site.origin)?;
    left.host.freeze(true);
    left.wait(|e| matches!(e,E::Dialog(Event::Closed(id)) if *id==prompt.id))?;
    left.host.freeze(false);
    // Closed retires the native request. Wait for the suspended page's
    // prompt() to return too, before sending a click to the document.
    left.title("Canceled")?;
    assert!(!left.host.answer_dialog(DialogReply {
        id: prompt.id,
        value: Some("later".into())
    }));
    let prompt = ask(&mut left, 125., DialogKind::Prompt, &site.origin)?;
    let next = format!("{}/second", other.origin);
    left.host.web(A::Load(next.clone()));
    left.wait(|e| matches!(e,E::Dialog(Event::Closed(id)) if *id==prompt.id))?;
    left.title("Cliffs")?;
    left.address(&next, true)?;
    assert!(!left.host.answer_dialog(DialogReply::dismiss(prompt.id)));

    // Disposable Preview and protected windows do not join a profile.
    let mut preview = single(&url)?;
    preview.title("Prompts")?;
    preview.painted([0xd0, 0x70, 0x14, 0xff])?;
    preview.click(74.);
    preview.title("Declined")?;
    assert!(!preview.seen.iter().any(|e| matches!(e, E::Dialog(_))));
    Ok(())
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn browser_dialogs() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    exercise(
        |profile, url, size| profile.chromium(binary.clone().into(), url, size, true),
        Tab::open,
    )
}
#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_dialogs() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    exercise(
        |profile, url, size| profile.gecko(binary.clone().into(), url, size),
        Tab::gecko,
    )
}
#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_keyboard_after_dialog() -> Result<()> {
    let site = Site::new(String::new())?;
    let mut profile = SiteData::default();
    let path = env::var("MELLOW_GECKO")?;
    let url = format!("{}/dialogs", site.origin);
    let mut page = Tab {
        host: profile.gecko(path.into(), url, Size::new(720, 460))?,
        seen: vec![],
    };
    page.title("Prompts")?;
    page.painted([0xd0, 0x70, 0x14, 0xff])?;
    page.host.web(A::Focus(true));
    for (response, title, expected) in [
        (Some("Trail"), "Trail", "Typed s"),
        (None, "Dismissed", "Typed ss"),
    ] {
        page.type_key(80, 0, "p");
        let prompt = question(&mut page, DialogKind::Prompt, &site.origin)?;
        // A synchronous prompt can easily outlive the 700 ms input watchdog.
        // Never replay keys typed into the dialog on the underlying page.
        page.type_key(84, 0, "t");
        thread::sleep(Duration::from_millis(1000));
        answer(&mut page, &prompt, response, title)?;
        assert!(!page.seen.iter().any(|e| matches!(e, E::InputInterrupted)));
        page.type_key(83, 0, "s");
        page.title(expected)?;
    }
    Ok(())
}
