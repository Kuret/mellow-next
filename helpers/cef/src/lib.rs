//! The Windows host is loaded into the distribution's sandbox bootstrap.
#![cfg(target_os = "windows")]
mod worker;

// Prefix of cef_version_info_t from the headers of the pinned CEF. CEF
// owns this structure for the lifetime of the bootstrap. We never read
// the optional installer fields that follow the compatibility string.
#[repr(C)]
struct BootstrapVersion {
    size: usize,
    version: [i32; 8],
    sandbox_compat: [u8; 17],
}

impl BootstrapVersion {
    /// Compare with the crate we built against. It lacks the commit number and
    /// the sandbox hash, which scripts/cef_sdk.py records from the same headers.
    fn supported(&self) -> bool {
        use cef::sys;
        let sdk = serde_json::from_str::<serde_json::Value>(include_str!("../sdk.json"));
        let Ok(pins) = sdk.map(|sdk| sdk["windows64"].clone()) else {
            return false;
        };
        let commit = pins["commit"].as_i64().and_then(|n| i32::try_from(n).ok());
        let version = commit.map(|commit| {
            [
                sys::CEF_VERSION_MAJOR,
                sys::CEF_VERSION_MINOR,
                sys::CEF_VERSION_PATCH,
                commit,
                sys::CHROME_VERSION_MAJOR,
                sys::CHROME_VERSION_MINOR,
                sys::CHROME_VERSION_BUILD,
                sys::CHROME_VERSION_PATCH,
            ]
        });
        let sandbox = pins["sandbox"].as_str().map(|hash| format!("{hash}\0"));
        version == Some(self.version)
            && sandbox.is_some_and(|hash| hash.as_bytes() == self.sandbox_compat)
    }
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
        version.cast::<usize>().read() >= size_of::<BootstrapVersion>() && (*version).supported()
    };
    if !compatible {
        eprintln!(
            "Use the CEF {}.{}.{} sandbox bootstrap supplied with this build.",
            cef::sys::CEF_VERSION_MAJOR,
            cef::sys::CEF_VERSION_MINOR,
            cef::sys::CEF_VERSION_PATCH
        );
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
