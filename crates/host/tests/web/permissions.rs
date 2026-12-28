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

pub(super) fn check(host: Box<dyn Host>, url: &str, synthetic: bool) -> Result<()> {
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
#[cfg(target_os = "linux")]
pub(super) const CAPTURE: &str = r#"<!doctype html><meta charset=utf-8><title>Call</title>
<style>body{margin:0;background:#1470d0}button{display:block;width:220px;height:50px}
iframe{display:block;border:none;width:250px;height:50px}</style>
<button onclick="start(true,false)">Audio</button>
<button onclick="start(false,true)">Video</button>
<button onclick="start(true,true)">Both</button>
<button onclick="if (window.tracks) tracks.forEach(t=>t.stop());document.title='Ended'">Stop</button>
<iframe allow="microphone; camera" srcdoc="<body style='margin:0'><button style='width:200px;height:50px' onclick='run()'>Frame</button><script>
    async function run(){
        try{
            const s=await navigator.mediaDevices.getUserMedia({video:true,audio:true});
            s.getTracks().forEach(t=>t.stop());
            parent.document.title='Frame captured';
        }catch(e){parent.document.title='Frame '+e.name;}
    }
</script>"></iframe>
<button onclick="location.hash='next';document.title='Changed'">Change</button>
<button onclick="tracks.find(t=>t.kind==='video').stop();document.title='Only audio'">Stop camera</button>
<button onclick="start(true,true,true)">Quick stop</button>
<script>
async function start(audio,video,quick=false){
    document.title='Asked';
    try{
        const stream=await navigator.mediaDevices.getUserMedia({video,audio});
        window.tracks=stream.getTracks();
        if (quick) {
            tracks.forEach(t=>t.stop());
            document.title="Quick stop";
            return;
        }
        document.title='Started '+tracks.map(t=>t.kind).sort().join(' ');
    }catch(error){document.title='Denied '+error.name}
}
</script>"#;

#[cfg(target_os = "linux")]
#[test]
#[ignore = "Requires Chromium plus bubblewrap with synthetic input devices"]
fn browser_capture_consent() -> Result<()> {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::PathBuf,
    };
    let binary = PathBuf::from(env::var("MELLOW_CEF_OSR")?).canonicalize()?;
    let folder = tempfile::tempdir()?;
    symlink(binary.parent().unwrap(), folder.path().join("runtime"))?;
    symlink(binary, folder.path().join("browser"))?;
    let launch = folder.path().join("isolated-devices");
    // Never use a real input device in this test, even if a future runtime
    // ignores Chromium's synthetic capture flag. No host audio session either.
    fs::write(
        &launch,
        br#"#!/bin/sh
set -eu
base=${0%/*}
exec bwrap --die-with-parent --ro-bind / / --dev /dev --tmpfs /run --unshare-ipc --unshare-pid --proc /proc \
 --bind "$MELLOW_HOST_HOME" "$MELLOW_HOST_HOME" --setenv LD_LIBRARY_PATH "$base/runtime" \
 "$base/browser" --use-fake-device-for-media-stream "$@"
"#,
    )?;
    fs::set_permissions(&launch, fs::Permissions::from_mode(0o700))?;
    check_capture(false, |profile, url, size| {
        profile.chromium(launch.clone(), url, size, true)
    })
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "Requires Gecko plus bubblewrap with synthetic input devices"]
fn gecko_capture_consent() -> Result<()> {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::PathBuf,
    };
    let binary = PathBuf::from(env::var("MELLOW_GECKO")?).canonicalize()?;
    let folder = tempfile::tempdir()?;
    symlink(binary, folder.path().join("browser"))?;
    let launch = folder.path().join("test-gecko");
    // Only the disposable test profile ever sees these prefs. Keep the
    // normal consent path even for synthetic tracks. Expose no host
    // camera, sound device, audio server, or desktop portal to this process.
    fs::write(
        &launch,
        br#"#!/bin/sh
set -eu
base=${0%/*}
prefs="$MELLOW_HOST_HOME/profile/user.js"
test -f "$prefs" && test ! -L "$prefs" || exit 1
cat >>"$prefs" <<'PREFS'

user_pref("media.navigator.streams.fake", true);
user_pref("media.navigator.permission.fake", true);
PREFS
exec bwrap --die-with-parent --ro-bind / / --dev /dev --tmpfs /run --unshare-ipc --unshare-pid --proc /proc \
 --bind "$MELLOW_HOST_HOME" "$MELLOW_HOST_HOME" "$base/browser" "$@"
"#,
    )?;
    fs::set_permissions(&launch, fs::Permissions::from_mode(0o700))?;
    check_capture(true, |profile, url, size| {
        profile.gecko(launch.clone(), url, size)
    })
}

#[cfg(target_os = "linux")]
fn check_capture(
    individual_tracks: bool,
    launch: impl Fn(&mut SiteData, String, Size) -> Result<Box<dyn Host>>,
) -> Result<()> {
    use mellow_host::{
        CaptureCommand as C, CaptureEvent as V, CaptureId, CaptureRequest, Devices::*,
    };
    let site = Site::new(String::new())?;
    let url = format!("{}/capture", site.origin);
    let mut profile = SiteData::default();
    let mut open = || -> Result<Tab> {
        let host = launch(&mut profile, url.clone(), Size::new(720, 460))?;
        let mut tab = Tab { host, seen: vec![] };
        tab.address(&url, true)?;
        tab.title("Call")?;
        tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
        tab.painted([0xd0, 0x70, 0x14, 0xff])?;
        ensure!(tab.host.can_request_capture());
        tab.seen.clear();
        Ok(tab)
    };
    let mut a = open()?;
    let mut b = open()?;
    let listen = |tab: &mut Tab, id| -> Result<()> {
        ensure!(tab.host.capture(C::Listen {
            id,
            origin: site.origin.clone()
        }));
        tab.wait(|e| *e == E::Capture(V::Listening(id)))
    };
    let denied = |tab: &mut Tab| tab.title("Denied NotAllowedError");
    let request = |n, devices| CaptureRequest {
        id: CaptureId::new(n).unwrap(),
        origin: site.origin.clone(),
        devices,
    };
    let ask = |tab: &mut Tab, r: &CaptureRequest, y| -> Result<()> {
        listen(tab, r.id)?;
        tab.click(y);
        tab.wait(|e| matches!(e,E::Capture(V::Asked(req)) if req==r))
    };
    let ended = |tab: &mut Tab, id| tab.wait(|e| *e == E::Capture(V::Ended(id)));

    let r = request(1, Camera);
    a.host.capture(C::Listen {
        id: r.id,
        origin: "https://other.invalid".into(),
    });
    ended(&mut a, r.id)?;
    a.click(75.);
    denied(&mut a)?;

    let r = request(2, Camera);
    ask(&mut a, &r, 75.)?;
    // A reply naming the other device cannot approve this prompt.
    a.host.capture(C::Allow(request(2, Microphone)));
    denied(&mut a)?;
    ended(&mut a, r.id)?;

    let r = request(3, Microphone);
    ask(&mut a, &r, 25.)?;
    a.host.freeze(true);
    assert!(!a.host.capture(C::Allow(r.clone())));
    ended(&mut a, r.id)?;
    a.host.freeze(false);
    denied(&mut a)?;
    let r = request(4, Camera);
    ask(&mut a, &r, 75.)?;
    a.host.capture(C::Cancel(r.id));
    denied(&mut a)?;
    ended(&mut a, r.id)?;
    a.host.capture(C::Allow(r));
    a.click(75.);
    denied(&mut a)?;

    for (n, devices, y, title) in [
        (5, Camera, 75., "Started video"),
        (6, Microphone, 25., "Started audio"),
        (7, Both, 125., "Started audio video"),
    ] {
        let r = request(n, devices);
        ask(&mut a, &r, y)?;
        b.host.capture(C::Allow(r.clone()));
        b.click(y);
        denied(&mut b)?;
        a.host.capture(C::Allow(r.clone()));
        a.wait(|e| *e == E::Capture(V::Granted(r.clone())))?;
        a.title(title)?;
        a.wait(|e| *e == E::Capture(V::InUse { id: r.id, devices }))?;
        // A second tab in the exact same profile still has no grant.
        b.click(y);
        denied(&mut b)?;
        if devices == Both {
            a.click(325.);
            a.title("Only audio")?;
            // CEF reports the active stream until its final track closes.
            if individual_tracks {
                a.wait(|e| {
                    *e == E::Capture(V::InUse {
                        id: r.id,
                        devices: Microphone,
                    })
                })?;
            }
            ensure!(!a.seen.contains(&E::Capture(V::Ended(r.id))));
        }
        a.click(175.);
        a.title("Ended")?;
        ended(&mut a, r.id)?;
        a.click(y);
        denied(&mut a)?;
    }

    let r = request(8, Both);
    listen(&mut a, r.id)?;
    a.click(225.);
    a.title("Frame NotAllowedError")?;
    a.host.capture(C::Cancel(r.id));
    ended(&mut a, r.id)?;
    // A same-document change invalidates the displayed prompt too.
    let r = request(9, Camera);
    ask(&mut a, &r, 75.)?;
    a.click(275.);
    a.title("Changed")?;
    ended(&mut a, r.id)?;
    a.host.capture(C::Allow(r));
    denied(&mut a)?;
    let r = request(10, Microphone);
    ask(&mut a, &r, 25.)?;
    a.seen.clear();
    a.host.web(A::Reload { fresh: false });
    ended(&mut a, r.id)?;
    a.host.capture(C::Allow(r));
    a.wait(|e| {
        matches!(
            e,
            E::Address {
                same_document: false,
                ..
            }
        )
    })?;
    a.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
    a.title("Call")?;
    a.seen.clear();
    a.click(25.);
    denied(&mut a)?;

    let r = request(11, Both);
    ask(&mut a, &r, 375.)?;
    a.host.capture(C::Allow(r.clone()));
    a.title("Quick stop")?;
    ended(&mut a, r.id)?;

    let r = request(12, Microphone);
    ask(&mut a, &r, 25.)?;
    a.host.capture(C::Allow(r.clone()));
    a.title("Started audio")?;
    drop(a);
    let deadline = Instant::now() + Duration::from_secs(3);
    while profile.releasing_capture() {
        ensure!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    b.click(75.);
    denied(&mut b)?;
    let mut restricted = SiteData::restricted(None);
    let host = launch(&mut restricted, url.clone(), Size::new(720, 460))?;
    ensure!(!host.can_request_capture());
    ensure!(!host.capture(C::Listen {
        id: r.id,
        origin: site.origin.clone()
    }));
    let mut tab = Tab { host, seen: vec![] };
    tab.address(&url, true)?;
    tab.title("Call")?;
    tab.painted([0xd0, 0x70, 0x14, 0xff])?;
    tab.click(125.);
    tab.wait(|e| matches!(e, E::Title { title, .. } if matches!(title.as_str(), "Denied TypeError" | "Denied NotAllowedError")))?;
    ensure!(!tab.seen.iter().any(|e| matches!(e, E::Capture(_))));
    Ok(())
}
