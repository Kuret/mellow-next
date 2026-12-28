//! A tiny input method for the private headless display used by browser-smoke.
//! No keyboard grab, surrounding-text queries, network or real desktop.
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{bail, ensure};
    use std::{env, io, os::unix::net::UnixStream, path::PathBuf};
    use wayland_client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{
            wl_registry::{self, WlRegistry},
            wl_seat::WlSeat,
        },
    };
    use wayland_protocols_misc::zwp_input_method_v2::client::{
        zwp_input_method_manager_v2::ZwpInputMethodManagerV2 as Manager,
        zwp_input_method_v2::{Event, ZwpInputMethodV2 as Method},
    };
    #[derive(Default)]
    struct State {
        serial: u32,
        active: bool,
    }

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

    impl Dispatch<Method, ()> for State {
        fn event(
            state: &mut Self,
            _: &Method,
            event: Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                Event::Activate => state.active = true,
                Event::Deactivate | Event::Unavailable => state.active = false,
                Event::Done => state.serial = state.serial.wrapping_add(1),
                _ => {}
            }
        }
    }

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
    let input = manager.get_input_method(&seat, &handle, ());
    let mut state = State::default();
    queue.roundtrip(&mut state)?;
    for line in io::stdin().lines() {
        queue.roundtrip(&mut state)?;
        ensure!(state.active);
        match line?.as_str() {
            "initial" => input.set_preedit_string("に".into(), 3, 3),
            "convert" => input.set_preedit_string("にほん🗾".into(), 0, 9),
            "commit" => input.commit_string("日本".into()),
            "latin" => input.commit_string("a".into()),
            "cancel" => input.set_preedit_string(String::new(), 0, 0),
            _ => bail!("invalid test step"),
        }
        input.commit(state.serial);
        queue.roundtrip(&mut state)?;
        println!("done");
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
