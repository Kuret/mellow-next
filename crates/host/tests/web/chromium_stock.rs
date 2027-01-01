//! Pair the uBlock Origin helper with stock CEF only on this negative path.
//! Neither the ordinary helper nor comparison may contact the test page.
use super::*;
use mellow_host::SiteData;

#[test]
#[ignore = "Requires the uBlock Origin helper with unmodified CEF"]
fn unavailable_extension_stops_both_launch_paths() -> Result<()> {
    let binary = env::var("MELLOW_CEF_UBO")?;
    let size = Size::new(720, 460);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let url = format!("http://{}/protection", listener.local_addr()?);
    let mut profile = SiteData::default();
    for comparison in [false, true] {
        let host = if comparison {
            mellow_host::compare_chromium(url.clone(), size, false)?
        } else {
            profile.chromium_ubo(binary.clone().into(), url.clone(), size)?
        };
        let start = Instant::now();
        loop {
            assert!(host.events().is_empty());
            if let Some(reason) = host.error() {
                ensure!(reason.contains("CEF stopped"), "{reason}");
                break;
            }
            ensure!(start.elapsed() < Duration::from_secs(12));
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    // Not just any crash. The extension is complete, so the helper got as far
    // as the framework.
    for (mode, vars) in [
        ("-ubo", &[("MELLOW_PROFILE", "1")][..]),
        ("-ubo-compare", &[]),
    ] {
        let reason = refusal(&binary, mode, vars)?;
        ensure!(
            reason.contains("Use the patched CEF build with uBlock Origin support"),
            "{reason}"
        );
    }
    Ok(())
}
