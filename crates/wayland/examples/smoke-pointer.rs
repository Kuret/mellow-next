//! Add a pointer capability to the isolated, headless Sway test seat.
//! The test writes coordinates on a private pipe. Do not select the
//! developer's compositor, even if a test setup step failed.
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{bail, ensure};
    use std::{env, io, os::unix::net::UnixStream, path::PathBuf};
    use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};
    use wayland_client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::wl_registry::{self, WlRegistry},
    };
    use wayland_protocols_wlr::virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Manager,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
    };
    struct Seat;
    impl Dispatch<WlRegistry, GlobalListContents> for Seat {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    delegate_noop!(Seat: ignore Manager);
    delegate_noop!(Seat: ignore Pointer);

    let root = PathBuf::from(env::args_os().nth(1).expect("private display directory"));
    let socket = env::var("WAYLAND_DISPLAY")?;
    ensure!(env::var("WLR_BACKENDS")? == "headless");
    ensure!(env::var_os("XDG_RUNTIME_DIR").as_deref() == Some(root.as_os_str()));
    ensure!(socket.starts_with("wayland-") && !socket.contains('/'));
    let connection = Connection::from_socket(UnixStream::connect(root.join(socket))?)?;
    let (globals, mut queue) = registry_queue_init::<Seat>(&connection)?;
    let handle = queue.handle();
    let manager: Manager = globals.bind(&handle, 1..=1, ())?;
    let pointer = manager.create_virtual_pointer(None, &handle, ());
    queue.roundtrip(&mut Seat)?;
    const BTN_LEFT: u32 = 0x110;
    const BTN_RIGHT: u32 = 0x111;
    const BTN_MIDDLE: u32 = 0x112;
    let started = std::time::Instant::now();
    for line in io::stdin().lines() {
        let now = started.elapsed().as_millis() as u32;
        let command = line?;
        match command.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["move", x, y, width, height] => pointer.motion_absolute(
                now,
                x.parse()?,
                y.parse()?,
                width.parse()?,
                height.parse()?,
            ),
            [key @ ("right" | "middle")] => {
                let button = if *key == "right" {
                    BTN_RIGHT
                } else {
                    BTN_MIDDLE
                };
                pointer.button(now, button, ButtonState::Pressed);
                pointer.frame();
                pointer.button(now, button, ButtonState::Released);
            }
            ["wheel", dy] => {
                let steps: i32 = dy.parse()?;
                pointer.axis_source(AxisSource::Wheel);
                pointer.axis_discrete(now, Axis::VerticalScroll, f64::from(steps) * 15., steps);
            }
            ["press"] => pointer.button(now, BTN_LEFT, ButtonState::Pressed),
            ["release"] => pointer.button(now, BTN_LEFT, ButtonState::Released),
            _ => bail!("invalid pointer input"),
        }
        pointer.frame();
        queue.roundtrip(&mut Seat)?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
