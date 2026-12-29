//! Exercise real key positions through the nested Sway compositor. A
//! symbol-only wtype layout assigns the first glyph to evdev 1 (Escape).
//! This test sends only a fixed sequence on the disposable headless seat.
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use smithay::input::keyboard::xkb;
    use std::{
        env,
        io::Write,
        os::{fd::AsFd, unix::net::UnixStream},
        path::PathBuf,
        time::{Duration, Instant},
    };
    use wayland_client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_registry::{self, WlRegistry},
            wl_seat::WlSeat,
        },
    };
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 as Manager,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1 as Keyboard,
    };
    struct State;
    impl Dispatch<WlRegistry, GlobalListContents> for State {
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
    delegate_noop!(State: ignore Manager);
    delegate_noop!(State: ignore WlSeat);

    delegate_noop!(State: ignore Keyboard);

    let root = PathBuf::from(env::args_os().nth(1).expect("private display directory"));
    let socket = env::var("WAYLAND_DISPLAY")?;
    ensure!(env::var("WLR_BACKENDS")? == "headless");
    ensure!(env::var_os("XDG_RUNTIME_DIR").as_deref() == Some(root.as_os_str()));
    ensure!(socket.starts_with("wayland-") && !socket.contains('/'));
    let connection = Connection::from_socket(UnixStream::connect(root.join(socket))?)?;
    let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
    let handle = queue.handle();
    let manager: Manager = globals.bind(&handle, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
    let keyboard = manager.create_virtual_keyboard(&seat, &handle, ());
    let xkb = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let keymap = xkb::Keymap::new_from_names(
        &xkb,
        "evdev",
        "pc105",
        "us",
        "",
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .context("Missing test keyboard layout")?;
    let text = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
    let mut file = tempfile::tempfile()?;
    file.write_all(text.as_bytes())?;
    file.write_all(&[0])?;
    keyboard.keymap(1, file.as_fd(), (text.len() + 1).try_into()?);
    keyboard.modifiers(0, 0, 0, 0);
    queue.roundtrip(&mut State)?;
    std::thread::sleep(Duration::from_millis(450));
    let now = Instant::now();
    for code in [19, 24, 46, 37] {
        // rock
        for down in [1, 0] {
            keyboard.key(now.elapsed().as_millis() as u32, code, down);
            queue.roundtrip(&mut State)?;
            std::thread::sleep(Duration::from_millis(35));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
