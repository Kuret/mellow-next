use super::*;
use mellow_host::{ComparisonPort, Frame, compare::*, guide};
use std::num::NonZeroU32;

#[test]
#[ignore = "Requires the native mellow-ladybird-guide test executable"]
fn compiled_page_needs_no_origin() -> Result<()> {
    // Mellow labels the page with this port, but the helper must work
    // without an HTTP server. Any attempted connection fails the test.
    let origin = TcpListener::bind("127.0.0.1:0")?;
    origin.set_nonblocking(true)?;
    let url = format!("http://{}/case/guide", origin.local_addr()?);
    for scale in [1., 1.25, 2.] {
        let size = Size::new(720, 840).scaled(scale);
        let mut tab = Tab {
            host: guide::compare(url.clone(), size)?,
            seen: vec![],
        };
        ensure!(!tab.host.can_request_capture() && !tab.host.can_inspect());
        tab.host.web(A::Focus(true));
        tab.host.web(A::Mute(true));
        tab.address(&url, true)?;
        tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
        let selected = |f: &Frame, x: u32| {
            let y = (310. * scale) as usize;
            let x = (x as f32 * scale) as usize;
            let at = (y * f.size.width() as usize + x) * 4;
            f.size == size.pixels() && f.pixels[at..].starts_with(&[0x4b, 0x59, 0x20, 0xff])
        };
        tab.paint(|f| selected(f, 120))?;
        if guide::verifying() {
            tab.wait(|e| {
                matches!(e, E::Title { url: page, title }
                if page == &url && title.starts_with("Guide 0 0 "))
            })?;
        }
        let mut port = ComparisonPort::default();
        let at = Point::from_ratio(420. / 720., 310. / 840.).unwrap();
        let id = NonZeroU32::new(5).unwrap();
        port.send(
            &mut *tab.host,
            size,
            Command::Inspect(Probe {
                id,
                at,
                purpose: Purpose::Press,
                frame: vec![],
                reveal: false,
                expected: None,
            }),
            None,
        );
        tab.wait(
            |e| matches!(e, E::Compared(reply) if reply.id() == id && reply.clone().hit().is_ok()),
        )?;
        for action in [Action::Motion, Action::Press, Action::Release] {
            port.send(
                &mut *tab.host,
                size,
                Command::Deliver(Gesture { at, action }),
                None,
            );
        }
        tab.paint(|f| selected(f, 420) && !selected(f, 120))?;
        if guide::verifying() {
            tab.wait(|e| {
                matches!(e, E::Title { url: page, title }
                if page == &url && title.starts_with("Guide 1 1 "))
            })?;
        }
        for action in [A::Load(url.clone()), A::Back, A::Text("sample".into())] {
            tab.host.web(action);
            tab.wait(|e| *e == E::Refused)?;
        }
        tab.host.pulse(id, true);
        tab.wait(|e| *e == E::Pulse(id))?;
        ensure!(
            !tab.seen
                .iter()
                .any(|e| matches!(e, E::Open { .. } | E::Address { .. }))
        );
        tab.host.stop();
    }
    mellow_host::wait_for_renderers(Duration::from_secs(3));
    ensure!(
        matches!(origin.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    Ok(())
}
