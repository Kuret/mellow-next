use super::*;
use mellow_host::{ComparisonPort, compare::*, compare_ladybird, ladybird_fixture};
use std::num::NonZeroU32;

#[test]
#[ignore = "Requires the pinned Ladybird snapshot in a private loopback namespace"]
fn ladybird_linked_input() -> Result<()> {
    for url in [
        "https://example.test/case/compare",
        "http://localhost:9000/case/compare",
        "http://127.0.0.1:0/case/compare",
        "http://127.0.0.1:9000/case/another",
        "http://127.0.0.1:9000/case/compare?extra",
        "http://127.0.0.1:9000/case/compare#fragment",
        "http://127.0.0.1:8000@elsewhere.test:8080/case/compare",
    ] {
        ensure!(ladybird_fixture(url).is_none());
    }
    let site = Site::new(String::new())?;
    for scale in [1., 1.25, 1.5, 2.] {
        linked_at_scale(&site, Size::new(720, 460).scaled(scale))?;
    }
    Ok(())
}

fn linked_at_scale(site: &Site, size: Size) -> Result<()> {
    let url = format!("{}/case/compare", site.origin);
    let host = compare_ladybird(url.clone(), size)?;
    ensure!(!host.can_request_capture() && !host.can_inspect());
    let mut tab = Tab::new(host);
    tab.host.web(A::Focus(true));
    tab.host.web(A::Mute(true));
    tab.address(&url, true)?;
    tab.wait(|e| matches!(e, E::Loading { running: false, .. }))?;
    // The bottom right contains tiny labels that can cover the corner pixel.
    tab.paint(|frame| frame.pixels.starts_with(&[0xd0, 0x70, 0x14, 0xff]))?;
    for document in [false, true] {
        let id = NonZeroU32::new(if document { 2 } else { 1 }).unwrap();
        tab.host.pulse(id, document);
        tab.wait(|e| *e == E::Pulse(id))?;
    }
    let mut port = ComparisonPort::default();
    let at = |x, y| Point::from_ratio(x, y).unwrap();
    let mut inspect = |tab: &mut Tab, id, point, sensitive| -> Result<()> {
        let id = NonZeroU32::new(id).unwrap();
        port.send(
            &mut *tab.host,
            size,
            Command::Inspect(Probe {
                id,
                at: point,
                purpose: Purpose::Press,
                frame: vec![],
                reveal: false,
                expected: None,
            }),
            None,
        );
        tab.wait(|e| {
            matches!(e, E::Compared(reply) if reply.id() == id
                && reply.clone().hit().is_ok_and(|hit| hit.target.is(Target::SECRET) == sensitive))
        })
    };
    // This snapshot also supports -moz-appearance, so the button sits on the right.
    let next = at(0.63, 0.15);
    inspect(&mut tab, 3, next, false)?;
    inspect(&mut tab, 4, at(0.23, 0.9), true)?;
    inspect(&mut tab, 5, at(0.84, 0.9), false)?;
    let mut send = |tab: &mut Tab, point, action| {
        port.send(
            &mut *tab.host,
            size,
            Command::Deliver(Gesture { at: point, action }),
            None,
        );
    };
    send(&mut tab, next, Action::Motion);
    tab.title("Hovered")?;
    send(&mut tab, next, Action::Press);
    send(&mut tab, next, Action::Release);
    tab.title("Clicked 1")?;
    tab.address(&format!("{url}#ship1"), true)?;
    send(&mut tab, at(0.2, 0.36), Action::Press);
    send(&mut tab, at(0.75, 0.36), Action::Motion);
    send(&mut tab, at(0.75, 0.36), Action::Release);
    tab.title("Dragged 1")?;
    send(&mut tab, at(0.5, 0.65), Action::Wheel { dx: 0, dy: 240 });
    tab.title("Nested")?;
    tab.host.web(A::Zoom(125));
    tab.title("Resized")?;
    for denied in [
        A::Text("x".repeat(12 * 1024)),
        A::Key {
            code: 65,
            modifiers: 0,
            text: "a".into(),
            down: true,
        },
        A::Back,
        A::Load(format!("{}/another", site.origin)),
    ] {
        tab.host.web(denied);
        tab.wait(|e| *e == E::Refused)?;
    }
    ensure!(
        !tab.seen
            .iter()
            .any(|e| matches!(e, E::Address { .. } | E::Open { .. }))
    );
    Ok(())
}
