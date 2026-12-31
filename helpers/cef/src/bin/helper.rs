#[cfg(target_os = "macos")]
#[path = "../bundle.rs"]
mod bundle;
#[cfg(target_os = "macos")]
#[path = "../edits.rs"]
mod edits;
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let exe = std::env::current_exe()?;
    let mut args: Vec<_> = std::env::args_os().collect();
    // Chromium launches its code-sign clone cleanup helper directly, without
    // copying the CEF switches it gives the renderer and utility processes.
    // Let this helper find the same framework even inside another .app.
    if args
        .iter()
        .any(|arg| arg == "--type=code-sign-clone-cleanup")
    {
        let binary = exe.canonicalize()?;
        let bundle =
            bundle::containing(&binary).context("Start Chromium from its own app bundle.")?;
        args.retain(|arg| {
            !arg.as_bytes().starts_with(b"--main-bundle-path=")
                && !arg.as_bytes().starts_with(b"--framework-dir-path=")
        });
        let mut path = std::ffi::OsString::from("--main-bundle-path=");
        path.push(bundle);
        args.push(path);
    }
    let source: Vec<_> = args
        .iter()
        .map(|arg| CString::new(arg.as_bytes()))
        .collect::<Result<_, _>>()?;
    let mut argv: Vec<_> = source.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());
    let args = cef::MainArgs {
        argc: source.len() as i32,
        argv: argv.as_mut_ptr(),
    };
    let mut sandbox = cef::sandbox::Sandbox::new();
    sandbox.initialize(&args);
    let library = cef::library_loader::LibraryLoader::new(&exe, true);
    assert!(library.load());
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let code = cef::execute_process(
        Some(&args),
        Some(&mut edits::Observer::new(None)),
        std::ptr::null_mut(),
    );
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn main() {}
#[cfg(all(test, not(target_os = "macos"), not(feature = "experimental-ubo")))]
#[test]
fn mac_renderer_compiles_without_the_browser_process() {
    // The Mac subprocess links only the observer. An import of a worker
    // sibling can pass every other desktop test and still break this binary.
    #[path = "../edits.rs"]
    mod edits;
    let _ = edits::Observer::new;
}
