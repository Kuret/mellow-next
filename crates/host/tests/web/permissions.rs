//! Local secure context on loopback. A denial must settle the page's
//! request, even with no native permission bubble or OS device attached.
use super::*;
use mellow_host::SiteData;

pub(super) const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Permissions</title>
<style>body{margin:0;background:#1470d0}button{display:block;width:240px;height:50px}</style>
<button onclick="run('notify',notify)">Notifications</button>
<button onclick="run('position',locate)">Location</button>
<button onclick="run('audio',()=>capture('audio'))">Microphone</button>
<button onclick="run('video',()=>capture('video'))">Camera</button>
<button onclick="document.title='Responsive'">Check buttons</button>
<script>
  if (!isSecureContext) document.title='Unexpected insecure context';
  async function run(name, action) {
    document.title=name+' pending';
    let timer=setTimeout(()=>document.title=name+' unanswered',3500);
    try {
      const result=await action();
      document.title=name+' '+result;
    } catch (e) {
      document.title=name+' '+e.name;
    } finally { clearTimeout(timer); }
  }
  async function notify() {
    if (!window.Notification) return 'unavailable';
    return await Notification.requestPermission();
  }
  function locate() {
    if (!navigator.geolocation) return 'unavailable';
    return new Promise(resolve=>navigator.geolocation.getCurrentPosition(
      ()=>resolve('granted'), e=>resolve(e.code===1?'denied':'error '+e.code), {timeout:3000}));
  }
  async function capture(kind) {
    if (!navigator.mediaDevices?.getUserMedia) return 'unavailable';
    // Ask only for a nonexistent device. A separate Linux test uses
    // synthetic devices to reach the actual permission handler.
    const stream=await navigator.mediaDevices.getUserMedia({
      [kind]: {deviceId:{exact:'mellow-synthetic-nonexistent-device'}}
    });
    stream.getTracks().forEach(t=>t.stop());
    return 'granted';
  }
</script>"#;

fn check(host: Box<dyn Host>, url: &str, synthetic: bool) -> Result<()> {
    let mut tab = Tab { host, seen: vec![] };
    tab.address(url, true)?;
    tab.title("Permissions")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    for (i, name) in ["notify", "position", "audio", "video"]
        .into_iter()
        .enumerate()
    {
        tab.click(i as f64 * 50. + 25.);
        let prefix = format!("{name} ");
        tab.seen.clear();
        tab.wait(|e| {
            let E::Title { title, .. } = e else {
                return false;
            };
            let Some(status) = title.strip_prefix(&prefix) else {
                return false;
            };
            match name {
                "notify" => matches!(status, "denied" | "unavailable"),
                "position" => matches!(status, "denied" | "unavailable"),
                _ if synthetic => status == "NotAllowedError",
                _ => matches!(
                    status,
                    "NotAllowedError" | "NotFoundError" | "OverconstrainedError" | "unavailable"
                ),
            }
        })?;
        if synthetic && matches!(name, "audio" | "video") {
            assert!(tab.seen.iter().any(|e| matches!(e, E::Refused)));
        }
    }
    tab.click(225.);
    tab.title("Responsive")?;
    assert!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Dialog(_) | E::Open { .. } | E::Address { .. }))
    );
    Ok(())
}

#[test]
#[ignore = "Requires the Chromium helper"]
fn browser_permissions() -> Result<()> {
    let binary = env::var("MELLOW_CEF_OSR")?;
    let site = Site::new(String::new())?;
    let url = format!("{}/permissions", site.origin);
    let mut profile = SiteData::default();
    check(
        profile.chromium(binary.into(), url.clone(), Size::new(720, 460), true)?,
        &url,
        false,
    )
}

#[test]
#[ignore = "Requires Gecko with the Mellow chrome module"]
fn gecko_permissions() -> Result<()> {
    let binary = env::var("MELLOW_GECKO")?;
    let site = Site::new(String::new())?;
    let url = format!("{}/permissions", site.origin);
    let mut profile = SiteData::default();
    check(
        profile.gecko(binary.into(), url.clone(), Size::new(720, 460))?,
        &url,
        false,
    )
}
#[cfg(target_os = "linux")]
pub(super) fn synthetic_devices() -> Vec<u8> {
    PAGE.replace(
        "{deviceId:{exact:'mellow-synthetic-nonexistent-device'}}",
        "true",
    )
    .into_bytes()
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "Requires the Chromium helper on Linux"]
fn browser_synthetic_permissions() -> Result<()> {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::PathBuf,
    };
    let binary = PathBuf::from(env::var("MELLOW_CEF_OSR")?).canonicalize()?;
    let folder = tempfile::tempdir()?;
    symlink(binary.parent().unwrap(), folder.path().join("runtime"))?;
    symlink(binary, folder.path().join("browser"))?;
    let launch = folder.path().join("with-test-media");
    fs::write(
        &launch,
        br#"#!/bin/sh
set -eu
base=${0%/*}
export LD_LIBRARY_PATH="$base/runtime"
exec "$base/browser" --use-fake-device-for-media-stream "$@"
"#,
    )?;
    fs::set_permissions(&launch, fs::Permissions::from_mode(0o700))?;
    let site = Site::new(String::new())?;
    let url = format!("{}/test-devices", site.origin);
    let mut profile = SiteData::default();
    check(
        profile.chromium(launch, url.clone(), Size::new(720, 460), true)?,
        &url,
        true,
    )
}
