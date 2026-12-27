//! Local synthetic sign-in. Test web platform behavior from a real origin.
//! No external site, credentials or profile files are involved.
use super::*;
use mellow_host::SiteData;

pub(super) fn page(write: bool) -> Vec<u8> {
    let template = r#"<!doctype html><meta charset="utf-8">
    <style>body{background:#1470d0}input{width:128px}</style>
    <input autofocus oninput="document.title='Typed '+this.value">
    <script>
    async function check() {
      const write = WRITE;
      // A Strict cookie may be withheld on a new top-level navigation.
      // Test a same-origin request instead of weakening the cookie.
      const authenticated = await fetch('/signed-in').then(r=>r.text());
      const db = await new Promise((ok,fail) => {
        const open = indexedDB.open('notes',1);
        open.onupgradeneeded = () => open.result.createObjectStore('log');
        open.onsuccess = () => ok(open.result);
        open.onerror = () => fail(open.error);
      });
      const cache = await caches.open('log');
      if (write) {
        localStorage.setItem('sign','local');
        sessionStorage.setItem('state','page');
        const reg=await navigator.serviceWorker.register('/scope/sw.js');
        const worker=reg.active||reg.waiting||reg.installing;
        if(worker.state!=='activated'){
          await new Promise((ok,fail) => {
            worker.onstatechange = () => {
              if(worker.state==='activated') ok();
              if(worker.state==='redundant') fail(new Error());
            };
          });
        }
        await cache.put('/entry',new Response('cache'));
        await new Promise((ok,fail) => {
          const t = db.transaction('log','readwrite');
          t.objectStore('log').put('index','entry');
          t.oncomplete=ok;
          t.onabort=fail;
        });
      }
      const entry = await new Promise((ok,fail)=>{
        const request=db.transaction('log').objectStore('log').get('entry');
        request.onsuccess = () => ok(request.result);
        request.onerror = () => fail(request.error);
      });
      db.close();
      const item = await cache.match('/entry');
      const registration = await navigator.serviceWorker.getRegistration('/scope/current');
      document.title=['Ready',authenticated,localStorage.getItem('sign')||'-',
        sessionStorage.getItem('state')||'-',entry||'-',item ? await item.text() : '-',registration?.active?'worker':'-'].join(' ');
    }
    check().catch(e=>{document.title='Failed '+e.name});
    </script>"#;
    template.replace("WRITE", &write.to_string()).into_bytes()
}

#[test]
#[ignore = "requires the Chromium helper"]
fn browser_partition() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    exercise(|profile, url, size| profile.chromium(binary.clone().into(), url, size, true))
}

#[test]
#[ignore = "requires the Gecko helper"]
fn gecko_partition() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    exercise(|profile, url, size| profile.gecko(binary.clone().into(), url, size))
}

fn exercise(launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>) -> Result<()> {
    let site = Site::new(String::new())?;
    let open = |owner: &mut SiteData, path: &str| -> Result<Tab> {
        let host = launch(
            owner,
            format!("{}/{path}", site.origin),
            Size::new(720, 460),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut main = SiteData::default();
    let mut other = SiteData::default();
    let mut first = open(&mut main, "write-state")?;
    first.title("Ready cookie local page index cache worker")?;
    first.painted([0xd0, 0x70, 0x14, 0xff])?;
    let pulse = std::num::NonZeroU32::new(89).unwrap();
    first.host.pulse(pulse, true);
    first.wait(|e| *e == E::Pulse(pulse))?;
    assert!(!first.host.restart_stalled());
    first.host.freeze(true);
    let mut sibling = open(&mut main, "read-state")?;
    sibling.title("Ready cookie local - index cache worker")?;
    sibling.painted([0xd0, 0x70, 0x14, 0xff])?;
    let mut isolated = open(&mut other, "read-state")?;
    isolated.title("Ready guest - - - - -")?;
    isolated.painted([0xd0, 0x70, 0x14, 0xff])?;
    // Input, frames and focus must reach just the requested view.
    sibling.host.web(A::Focus(true));
    sibling.host.web(A::Text("one".into()));
    sibling.title("Typed one")?;
    first.host.freeze(false);
    first.host.web(A::Focus(true));
    first.host.web(A::Text("two".into()));
    first.title("Typed two")?;
    first.host.send(Input::Resize(Size::new(604, 304)));
    first.paint(|frame| frame.size == Size::new(604, 304))?;
    assert!(
        !sibling
            .seen
            .iter()
            .any(|e| matches!(e, E::Title{title,..} if title=="Typed two"))
    );
    drop(first);
    sibling.host.web(A::Focus(true));
    sibling.host.web(A::Text("more".into()));
    sibling.title("Typed onemore")?;
    drop(sibling);
    // Closing every tab keeps this temporary session alive until the
    // partition itself closes. A new owner always gets a new profile.
    let mut next = open(&mut main, "read-state")?;
    next.title("Ready cookie local - index cache worker")?;
    drop(main);
    assert!(next.host.error().is_some());
    let mut reset = SiteData::default();
    let mut fresh = open(&mut reset, "read-state")?;
    fresh.title("Ready guest - - - - -")?;
    Ok(())
}
#[test]
#[ignore = "Requires Gecko with the signed extension"]
fn gecko_partition_picker() -> Result<()> {
    let a = Site::new(String::new())?;
    let origin = a.origin.replace("127.0.0.1", "rules.localhost");
    let url = format!("{origin}/picker");
    let mut profile = SiteData::default();
    let mut other = SiteData::default();
    let open = |owner: &mut SiteData| -> Result<Tab> {
        let host = owner.gecko(
            env::var("MELLOW_GECKO")?.into(),
            url.clone(),
            Size::new(720, 900),
        )?;
        Ok(Tab { host, seen: vec![] })
    };
    let mut existing = open(&mut profile)?;
    existing.title("Target visible")?;
    apply_picker(open(&mut profile)?, &url)?;
    existing.host.web(A::Reload { fresh: true });
    existing.title("Target hidden")?;
    let mut new_tab = open(&mut profile)?;
    new_tab.title("Target hidden")?;
    let mut isolated = open(&mut other)?;
    isolated.title("Target visible")?;
    isolated.paint(|f| f.pixels[(720 * 110 + 85) * 4..][..4] == [16, 106, 208, 255])?;
    Ok(())
}
