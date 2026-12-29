//! Exercise the real chooser callback and a multipart form on loopback.
use super::*;
use mellow_host::{SiteData, UploadEvent as Event, UploadId, UploadRequest};
use std::io::Read;

pub(super) const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Pick</title>
<style>body{margin:0;background:#1470d0}input,button{box-sizing:border-box;display:block;width:240px;height:50px}</style>
<input type=file accept=".txt" id=single>
<input type=file multiple id=many>
<button id=use>Choose from a button</button>
<input type=file webkitdirectory>
<button onclick="document.body.style.background='#327aba';document.title='Responsive'">Back</button>
<iframe sandbox="allow-scripts" style="border:0;width:230px;height:60px" srcdoc="<body style='margin:0;background:#02abcd'><input type=file style='height:50px;width:210px' onclick='if(event.isTrusted)parent.postMessage(1,&quot;*&quot;)'>"></iframe>
<button style="position:absolute;left:300px;top:320px" onclick="single.multiple=true;document.title='Multiple'">Multiple</button>
<button style="position:absolute;left:300px;top:385px" onclick="single.disabled=true;document.title='Disabled'">Disable</button>
<button style="position:absolute;top:320px" onclick="single.replaceWith(single.cloneNode());document.title='Replaced'">Replace</button>
<button style="position:absolute;top:385px" onclick="history.pushState(null,'','?next');document.title='Next'">Next step</button>
<script>
  addEventListener("message",e=>{ if(e.source===frames[0] && e.data===1)document.title="Frame clicked" });
  document.getElementById("use").onclick=()=>single.click();
  addEventListener("change", async e=>{
    try {
      const chosen=e.target.files;
      if(e.target.value.includes('hidden-directory')) throw Error('path');
      if(chosen.length === 1) {
        const first=chosen[0];
        document.title=first.name==='Düne.txt' && (await first.text())==='ridge' ? 'Single copy':'Wrong file';
      } else {
        const data=new FormData();
        for(const file of chosen) data.append('sample', file);
        const response=await fetch('/verify-upload',{method:'POST',body:data});
        document.title=await response.text();
      }
    } catch {document.title='File error';}
  });
</script>"#;

pub(super) fn verify(mut input: impl Read, length: usize) -> std::io::Result<Vec<u8>> {
    if length == 0 || length > 8192 {
        return Ok(b"Wrong length".to_vec());
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes)?;
    let form = String::from_utf8_lossy(&bytes);
    if form.matches("filename=\"Düne.txt\"").count() == 2
        && form.contains("\r\n\r\nridge\r\n")
        && form.contains("\r\n\r\nclouds\r\n")
        && !form.contains("hidden-directory")
    {
        Ok(b"Received both".to_vec())
    } else {
        Ok(b"Unexpected form".to_vec())
    }
}

pub(super) fn ask(tab: &mut Tab, at: f64, origin: &str, multiple: bool) -> Result<UploadRequest> {
    tab.click(at);
    let next = std::cell::RefCell::new(None);
    tab.wait(|e| {
        if let E::Upload(Event::Show(request)) = e {
            *next.borrow_mut() = Some(request.clone());
            true
        } else {
            false
        }
    })?;
    let request = next.into_inner().unwrap();
    assert_eq!(request.multiple, multiple);
    assert_eq!(request.origin, origin);
    Ok(request)
}

pub(super) fn closed(tab: &mut Tab, ticket: UploadId, accepted: bool) -> Result<()> {
    tab.wait(
        |e| matches!(e,E::Upload(Event::Closed{id,selected}) if *id==ticket && *selected==accepted),
    )?;
    assert!(!tab.host.answer_upload(ticket, None));
    Ok(())
}

pub(super) fn selections(
    tab: &mut Tab,
    sibling: &mut Tab,
    origin: &str,
    reports_refusals: bool,
) -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let data = scratch.path().join("hidden-directory");
    std::fs::create_dir(&data)?;
    let one = data.join("Düne.txt");
    let two = scratch.path().join("Düne.txt");
    std::fs::write(&one, "ridge")?;
    std::fs::write(&two, "clouds")?;
    let first = ask(tab, 22., origin, false)?;
    assert!(sibling.host.upload_target(first.id).is_none());
    assert!(!sibling.host.answer_upload(first.id, None));
    assert!(
        tab.host
            .upload_target(first.id)
            .unwrap()
            .choose(vec![one.clone(), two.clone()])
            .is_err()
    );
    assert!(tab.host.answer_upload(first.id, None));
    closed(tab, first.id, false)?;
    let button = ask(tab, 122., origin, false)?;
    assert!(button.id > first.id);
    let selection = tab
        .host
        .upload_target(button.id)
        .unwrap()
        .choose(vec![one.clone()])?;
    assert_eq!(selection.entries().collect::<Vec<_>>(), [("Düne.txt", 5)]);
    let prepared = selection.prepare()?;
    std::fs::write(&one, "changed while sharing")?;
    sibling.click(225.);
    sibling.title("Responsive")?;
    sibling.paint(|frame| {
        let start = 4 * (284 * 720 + 218);
        frame.pixels.ends_with(&[0xba, 0x7a, 0x32, 255])
            && frame.pixels[start..start + 4] == [0xcd, 0xab, 2, 255]
    })?;
    sibling.click(272.);
    sibling.title("Frame clicked")?;
    if reports_refusals {
        sibling.wait(|e| matches!(e, E::Refused))?;
    }
    sibling.click(174.);
    if reports_refusals {
        sibling.wait(|e| matches!(e, E::Refused))?;
    }
    // Some engines reject unsupported controls inside the renderer.
    sibling.click(225.);
    sibling.title("Responsive")?;
    assert!(!sibling.seen.iter().any(|e| matches!(e, E::Upload(_))));
    assert!(tab.host.answer_upload(button.id, Some(prepared)));
    closed(tab, button.id, true)?;
    tab.title("Single copy")?;
    tab.wait(|e| matches!(e, E::Edited))?;
    std::fs::write(&one, "ridge")?;

    let multiple = ask(tab, 72., origin, true)?;
    let choices = tab
        .host
        .upload_target(multiple.id)
        .unwrap()
        .choose(vec![one.clone(), two.clone()])?;
    assert!(
        tab.host
            .answer_upload(multiple.id, Some(choices.prepare()?))
    );
    closed(tab, multiple.id, true)?;
    tab.title("Received both")?;
    assert!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Address { .. } | E::Open { .. } | E::Dialog(_)))
    );
    let interrupted = ask(tab, 22., origin, false)?;
    let choice = tab
        .host
        .upload_target(interrupted.id)
        .unwrap()
        .choose(vec![one.clone()])?;
    tab.host.freeze(true);
    closed(tab, interrupted.id, false)?;
    tab.host.freeze(false);
    assert!(choice.prepare().is_err());
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    any(feature = "webkit-tests", feature = "ladybird-profiles")
))]
pub(super) fn late_reply(tab: &mut Tab, origin: &str) -> Result<()> {
    tab.title("Pick")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    let dir = tempfile::tempdir()?;
    let one = dir.path().join("Düne.txt");
    std::fs::write(&one, "ridge")?;
    let ticket = ask(tab, 22., origin, false)?;
    let selection = tab
        .host
        .upload_target(ticket.id)
        .unwrap()
        .choose(vec![one.clone()])?
        .prepare()?;
    // A site may replace the field while the user is in the picker.
    tab.click(340.);
    tab.title("Replaced")?;
    assert!(tab.host.answer_upload(ticket.id, Some(selection)));
    closed(tab, ticket.id, false)?;
    let fresh = ask(tab, 22., origin, false)?;
    let selection = tab
        .host
        .upload_target(fresh.id)
        .unwrap()
        .choose(vec![one])?
        .prepare()?;
    tab.click(405.);
    tab.title("Next")?;
    closed(tab, fresh.id, false)?;
    assert!(!tab.host.answer_upload(fresh.id, Some(selection)));
    assert!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Edited | E::Upload(_)))
    );
    Ok(())
}

pub(super) fn exercise(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
    single: fn(&str) -> Result<Tab>,
) -> Result<()> {
    let other = Site::new(String::new())?;
    let site = Site::new(other.origin.clone())?;
    let origin = &site.origin;
    let url = format!("{origin}/uploads");
    let scratch = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(scratch.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::saved(store);
    let mut open = || -> Result<Tab> {
        let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
        let mut tab = Tab { host, seen: vec![] };
        tab.title("Pick")?;
        tab.address(&url, true)?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        Ok(tab)
    };
    let mut tab = open()?;
    let mut sibling = open()?;
    selections(&mut tab, &mut sibling, origin, true)?;
    let two = scratch.path().join("Düne.txt");
    std::fs::write(&two, "clouds")?;
    let last = ask(&mut tab, 72., origin, true)?;
    let choice = tab
        .host
        .upload_target(last.id)
        .unwrap()
        .choose(vec![two])?
        .prepare()?;
    tab.host.web(A::Load(format!("{}/second", other.origin)));
    closed(&mut tab, last.id, false)?;
    tab.title("Cliffs")?;
    assert!(!tab.host.answer_upload(last.id, Some(choice)));

    let mut preview = single(&url)?;
    preview.title("Pick")?;
    preview.painted([0xd0, 0x70, 0x14, 0xff])?;
    preview.click(22.);
    preview.wait(|e| matches!(e, E::Refused))?;
    preview.click(225.);
    preview.title("Responsive")?;
    assert!(!preview.seen.iter().any(|e| matches!(e, E::Upload(_))));
    Ok(())
}

#[test]
#[ignore = "Requires Chromium with the local file chooser"]
fn browser_uploads() -> Result<()> {
    let path = env::var("MELLOW_CEF_OSR")?;
    exercise(
        |profile, url, size| profile.chromium(path.clone().into(), url, size, true),
        Tab::open,
    )
}
#[test]
#[ignore = "Requires Gecko with the local file chooser"]
fn gecko_uploads() -> Result<()> {
    let path = env::var("MELLOW_GECKO")?;
    exercise(
        |profile, url, size| profile.gecko(path.clone().into(), url, size),
        Tab::gecko,
    )
}
pub(super) fn restricted(
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    let site = Site::new(String::new())?;
    let data = tempfile::tempdir()?;
    let store = mellow_sites::Store::reserve(data.path(), mellow_model::Id::new_v4())?;
    let mut profile = SiteData::restricted(Some(store));
    let url = format!("{}/uploads", site.origin);
    let mut tab = Tab {
        host: launch(&mut profile, url.clone(), Size::new(720, 460))?,
        seen: vec![],
    };
    tab.title("Pick")?;
    tab.address(&url, true)?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for y in [22., 72.] {
        tab.seen.retain(|e| *e != E::Refused);
        tab.click(y);
        tab.wait(|e| {
            assert!(!matches!(e, E::Upload(_)), "{e:?}");
            *e == E::Refused
        })?;
    }
    tab.click(225.);
    tab.title("Responsive")?;
    assert!(!tab.seen.iter().any(|e| matches!(e, E::Upload(_))));
    assert!(tab.host.upload_target(UploadId::MIN).is_none());
    Ok(())
}

#[test]
#[ignore = "Requires Chromium with the local file chooser"]
fn browser_protected_uploads() -> Result<()> {
    let path = env::var("MELLOW_CEF_OSR")?;
    restricted(|profile, url, size| profile.chromium(path.clone().into(), url, size, true))
}
#[test]
#[ignore = "Requires Gecko with the local file chooser"]
fn gecko_protected_uploads() -> Result<()> {
    let path = env::var("MELLOW_GECKO")?;
    restricted(|profile, url, size| profile.gecko(path.clone().into(), url, size))
}
