//! The Windows host is loaded into the distribution's sandbox bootstrap.
#![cfg(target_os = "windows")]
mod worker;

#[unsafe(no_mangle)]
extern "C" fn RunWinMain(
    instance: cef::sys::HINSTANCE,
    _command_line: *const u8,
    _show: i32,
    sandbox: *mut u8,
) -> i32 {
    if sandbox.is_null() {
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
