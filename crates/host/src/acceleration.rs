//! Freeze the profile's choice before GPUI creates its graphics device.
//! The existing driver controls take precedence, including the software
//! override for recovery on a machine where the driver has stopped working.

use std::{env, ffi::OsStr, sync::OnceLock};

/// Whether the profile asks for the GPU, and whether this device has one.
static PROFILE: OnceLock<(bool, bool)> = OnceLock::new();

pub fn configure(enabled: bool) {
    let _ = PROFILE.set((enabled, enabled && device_present()));
}

/// The profile asks for the GPU and this device has none to offer.
pub fn unsupported() -> bool {
    !overridden() && PROFILE.get().is_some_and(|&(asked, found)| asked && !found)
}

// The driver checks stay where they are: Chromium's own blocklist, the
// Direct3D texture probe on Windows and the compositor's GPU round trip
// for Gecko. This only keeps a machine with no graphics device at all,
// such as a container, from starting a GPU process that can't work.
#[cfg(target_os = "linux")]
fn device_present() -> bool {
    render_nodes().next().is_some()
}

#[cfg(not(target_os = "linux"))]
fn device_present() -> bool {
    true
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Software,
    Chromium,
    Shared,
    Automatic,
}

fn select(value: Option<&OsStr>, saved: bool) -> Mode {
    match value {
        None if saved => Mode::Automatic,
        Some(v) if v == "1" => Mode::Chromium,
        Some(v) if v == "shared" => Mode::Shared,
        _ => Mode::Software,
    }
}

fn current() -> Mode {
    select(
        env::var_os("MELLOW_ACCELERATED").as_deref(),
        PROFILE.get().is_some_and(|&(_, usable)| usable),
    )
}

pub fn overridden() -> bool {
    env::var_os("MELLOW_ACCELERATED").is_some()
}

pub fn chromium() -> bool {
    current() != Mode::Software
}

pub fn shared() -> bool {
    matches!(current(), Mode::Shared | Mode::Automatic)
}

#[cfg(target_os = "linux")]
pub(crate) fn render_node() -> Option<std::path::PathBuf> {
    let mode = current();
    if !matches!(mode, Mode::Shared | Mode::Automatic) {
        return None;
    }
    if let Some(path) = env::var_os("MELLOW_GECKO_RENDER_NODE") {
        return Some(path.into());
    }
    if mode != Mode::Automatic {
        // Explicit shared-buffer tests control each engine independently.
        return None;
    }
    // Avoid guessing which card to use on hybrid systems. The private
    // compositor reopens with O_NOFOLLOW, validates the DRM node and tests
    // a complete GPU round trip before advertising DMA-BUF to Gecko.
    only_device(render_nodes())
}

/// The DRM render nodes this user can open.
#[cfg(target_os = "linux")]
fn render_nodes() -> impl Iterator<Item = std::path::PathBuf> {
    use rustix::fs::{Access, access};
    use std::{fs, os::unix::fs::FileTypeExt};

    fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let minor = name.to_str()?.strip_prefix("renderD")?;
            if minor.is_empty()
                || !minor.bytes().all(|c| c.is_ascii_digit())
                || !entry.file_type().ok()?.is_char_device()
            {
                return None;
            }
            let path = entry.path();
            access(&path, Access::READ_OK | Access::WRITE_OK).ok()?;
            Some(path)
        })
}

#[cfg(target_os = "linux")]
fn only_device<T>(mut devices: impl Iterator<Item = T>) -> Option<T> {
    let first = devices.next()?;
    devices.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_driver_controls_win_over_the_profile() {
        assert_eq!(select(None, false), Mode::Software);
        assert_eq!(select(None, true), Mode::Automatic);
        for saved in [true, false] {
            for invalid in ["", "0", "yes"] {
                assert_eq!(select(Some(invalid.as_ref()), saved), Mode::Software);
            }
            assert_eq!(select(Some("1".as_ref()), saved), Mode::Chromium);
            assert_eq!(select(Some("shared".as_ref()), saved), Mode::Shared);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gecko_auto_selection_requires_one_accessible_card() {
        assert_eq!(only_device(128..128), None);
        assert_eq!(only_device(129..130), Some(129));
        assert_eq!(only_device(128..130), None);
    }
}
