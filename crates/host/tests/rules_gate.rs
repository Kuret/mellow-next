//! Exercise the gate on the helper side of the process boundary.
use anyhow::Result;
use mellow_surface::{LIBRARY, ProfileCommand as P, RULES_DIR, RULES_UNUSABLE, RulesUpdate, Size};
use std::{
    env, fs,
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

#[test]
#[ignore = "requires stock CEF"]
fn no_request_before_verified_rules() -> Result<()> {
    for case in ["missing", "damaged", "late", "absent"] {
        let home = tempfile::tempdir()?;
        let server = TcpListener::bind("127.0.0.1:0")?;
        server.set_nonblocking(true)?;
        let base = "a".repeat(64);
        if case == "damaged" {
            fs::write(home.path().join(format!("{base}.rules")), b"corrupt")?;
        }
        let binary = fs::canonicalize(env::var("MELLOW_CEF_OSR")?)?;
        let mut child = Command::new(&binary)
            .env("LD_LIBRARY_PATH", binary.parent().unwrap())
            .env("HOME", home.path())
            .env("MELLOW_HOST_HOME", home.path())
            .env("MELLOW_PROFILE", "1")
            .env("MELLOW_MODE", mellow_surface::WEB_PROTOCOL)
            .env(RULES_DIR, home.path())
            .env(LIBRARY, env::var_os(LIBRARY).unwrap_or_default())
            .args([
                "--ozone-platform=headless",
                "--disable-gpu",
                "--no-first-run",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let id = 1.try_into().unwrap();
        let rules = P::Rules(RulesUpdate {
            lists: vec![],
            base,
            generation: 1,
            overlay: Default::default(),
        });
        let mut input = child.stdin.take().unwrap();
        if case == "missing" || case == "damaged" {
            rules.write(&mut input)?;
        }
        P::Prepare(id).write(&mut input)?;
        if case == "late" {
            rules.write(&mut input)?;
        }
        P::Open {
            space: None,
            id,
            size: Size::new(240, 160),
            url: format!("http://{}/", server.local_addr()?),
            shield: false,
            filtering: None,
            linked: false,
        }
        .write(&mut input)?;
        std::thread::sleep(Duration::from_millis(450));
        drop(input);
        let output = child.wait_with_output()?;
        assert_eq!(
            server.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "{case}"
        );
        assert_eq!(output.status.code(), Some(RULES_UNUSABLE), "{case}");
        assert!(output.stdout.is_empty(), "{case}");
    }
    Ok(())
}

/// Linux release measurement. No URL, rule or Space setting is logged.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "20 starts with a release CEF helper"]
fn chromium_rules_budget() -> Result<()> {
    use anyhow::ensure;
    use mellow_blocking::{Flavor, Target};
    use mellow_probe::blocking::{Gate, Site};
    use mellow_surface::{Control, Packet, ProfileReply, WebAction, WebEvent};
    use std::{io::BufReader, path::Path, sync::mpsc, thread, time::Instant};
    let root = tempfile::tempdir()?;
    let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    let manager = mellow_filters::Manager::open_on_thread(root.path(), &resources.join("lists"))?;
    manager.network(true, false);
    let (base, _guard) = manager.take(Target {
        flavor: Flavor::Chromium,
        mobile: false,
    })?;
    let binary = fs::canonicalize(env::var("MELLOW_CEF_OSR")?)?;
    let mut launch = Vec::new();
    let site = Site::shared();
    for _ in 0..20 {
        let home = tempfile::tempdir()?;
        let gate = Gate::start()?;
        fs::create_dir(home.path().join("sites"))?;
        let start = Instant::now();
        let mut child = Command::new(&binary)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LD_LIBRARY_PATH", binary.parent().unwrap())
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .env("MELLOW_HOST_HOME", home.path())
            .env("MELLOW_PROFILE", "1")
            .env("MELLOW_MODE", mellow_surface::WEB_PROTOCOL)
            .env("MELLOW_RULES_TIMING", "1")
            .env("MELLOW_SITES", home.path().join("sites"))
            .env(RULES_DIR, base.path.parent().unwrap())
            .env(LIBRARY, resources.join("ublock/library.json"))
            .args([
                "--ozone-platform=headless",
                "--disable-gpu",
                "--disable-background-networking",
                "--no-first-run",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(reply) = ProfileReply::read(&mut output) {
                if let Some(ProfileReply {
                    id,
                    packet:
                        Some(
                            packet @ (Packet::Prepared
                            | Packet::Event(WebEvent::Loading { running: false, .. })),
                        ),
                }) = reply
                    && send.send((id, packet)).is_err()
                {
                    break;
                }
            }
        });
        let id = 1.try_into()?;
        P::Rules(RulesUpdate {
            generation: 1,
            base: base.sha256.clone(),
            overlay: Default::default(),
            lists: vec![],
        })
        .write(&mut input)?;
        P::Prepare(id).write(&mut input)?;
        ensure!(matches!(
            events.recv_timeout(Duration::from_secs(8))?,
            (_, Packet::Prepared)
        ));
        let open = |id, url| P::Open {
            space: None,
            id,
            size: Size::new(480, 360),
            url,
            shield: true,
            filtering: None,
            linked: false,
        };
        let startup = start.elapsed();
        gate.ready();
        open(id, gate.url()).write(&mut input)?;
        let elapsed = startup + gate.opened(Duration::from_secs(8))?;
        launch.push(elapsed);
        eprintln!("rules launch {} us", elapsed.as_micros());
        let visit = site.open("frames");
        let view = 2.try_into()?;
        open(view, visit.url).write(&mut input)?;
        for round in 0..2 {
            while events.recv_timeout(Duration::from_secs(8))?.0 != view {}
            if round == 0 {
                P::Send {
                    id: view,
                    command: Control::Web(WebAction::Reload { fresh: true }),
                }
                .write(&mut input)?;
            }
        }
        P::Shutdown.write(&mut input)?;
        drop(input);
        ensure!(child.wait()?.success());
    }
    launch.sort();
    eprintln!("launch p95 {:?}", launch[18]);
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires the shipped seed and Python 3"]
fn standalone_retries_a_damaged_base_before_dispatching_input() -> Result<()> {
    use anyhow::ensure;
    use mellow_surface::{WebAction, WebEvent};
    use std::{os::unix::fs::PermissionsExt, path::Path, time::Instant};

    let root = tempfile::tempdir()?;
    let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    let manager = mellow_filters::Manager::open_on_thread(root.path(), &resources.join("lists"))?;
    manager.network(true, false);
    mellow_host::install_rules(manager, resources.join("ublock/library.json"));
    let binary = root.path().join("helper");
    fs::write(
        &binary,
        r#"#!/usr/bin/python3
import json, os, pathlib, struct, sys
def emit(event):
    data = json.dumps(event).encode()
    sys.stdout.buffer.write(b'MLE1' + struct.pack('<I', len(data)) + data)
    sys.stdout.buffer.flush()
assert 'Resize' in json.loads(input())['Input']
rules = json.loads(input())['Rules']
assert json.loads(input())['Web']['Load'] == 'https://example.test/'
base = pathlib.Path(os.environ['MELLOW_BLOCKING_DIR']) / (rules['base'] + '.rules')
first = pathlib.Path(__file__).with_name('refused')
if not first.exists():
    first.touch()
    emit({'Version':'1.0'})
    base.unlink()
    sys.exit(226)
assert base.is_file()
emit({'Version':'2.0'})
emit({'RulesApplied':rules['generation']})
assert json.loads(input())['Web']['Focus']
emit({'Title':{'url':'https://example.test/','title':'ready'}})
input()
"#,
    )?;
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
    let host = mellow_host::browse(
        binary,
        "https://example.test/".into(),
        Size::new(480, 360),
        true,
    )?;
    host.web(WebAction::Focus(true));
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = Vec::new();
    loop {
        seen.extend(host.events());
        if matches!(seen.last(),Some(WebEvent::Title{title,..}) if title=="ready") {
            break;
        }
        ensure!(
            host.error().is_none() && Instant::now() < deadline,
            "{:?} {seen:?}",
            host.error()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        matches!(seen.as_slice(), [WebEvent::Version(v),WebEvent::RulesApplied(_),WebEvent::Title{..}] if v=="2.0")
    );
    assert!(host.rules_fallback().is_some() && !host.rules_unusable());
    Ok(())
}
