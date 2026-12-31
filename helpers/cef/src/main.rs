#[cfg(any(test, target_os = "macos"))]
mod bundle;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(target_os = "windows"))]
mod worker;

#[cfg(not(target_os = "windows"))]
fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    let _library = mac::setup()?;
    let args = cef::args::Args::new();
    let code = worker::start(args.as_main_args(), std::ptr::null_mut())?;
    if code != 0 {
        std::process::exit(code)
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn main() {
    eprintln!("Start the CEF sandbox bootstrap from the bundle.");
    std::process::exit(1);
}
