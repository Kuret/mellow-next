//! The Windows host is loaded into the distribution's sandbox bootstrap.
#![cfg(target_os = "windows")]
mod worker;

// Prefix of cef_version_info_t from the pinned CEF 158.0.7 headers. CEF
// owns this structure for the lifetime of the bootstrap. We never read
// the optional installer fields that follow the compatibility string.
#[repr(C)]
struct BootstrapVersion {
    size: usize,
    version: [i32; 8],
    sandbox_compat: [u8; 17],
}

#[unsafe(no_mangle)]
extern "C" fn RunWinMain(
    instance: cef::sys::HINSTANCE,
    _command_line: *mut u16,
    _show: i32,
    sandbox: *mut u8,
    version: *const BootstrapVersion,
) -> i32 {
    if sandbox.is_null() || version.is_null() {
        return 1;
    }
    // SAFETY: the CEF bootstrap supplies the size-prefixed version record
    // described by cef_sandbox_win.h. Check the size before reading the prefix.
    let compatible = unsafe {
        version.cast::<usize>().read() >= size_of::<BootstrapVersion>()
            && (*version).version == [158, 0, 7, 3749, 158, 0, 8127, 108]
            && &(*version).sandbox_compat == b"289b33a8be8a12a3\0"
    };
    if !compatible {
        eprintln!("Use the CEF 158.0.7 sandbox bootstrap supplied with this build.");
        return 1;
    }
    let args = cef::MainArgs { instance };
    match worker::start(&args, sandbox) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}
