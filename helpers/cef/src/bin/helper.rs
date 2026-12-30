#[cfg(target_os = "macos")]
#[path = "../edits.rs"]
mod edits;
#[cfg(target_os = "macos")]
fn main() {
    let args = cef::args::Args::new();
    let mut sandbox = cef::sandbox::Sandbox::new();
    sandbox.initialize(args.as_main_args());
    let library = cef::library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), true);
    assert!(library.load());
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let code = cef::execute_process(
        Some(args.as_main_args()),
        Some(&mut edits::Observer::new(None)),
        std::ptr::null_mut(),
    );
    if code != 0 {
        std::process::exit(code);
    }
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
