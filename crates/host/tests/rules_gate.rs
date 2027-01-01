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
