fn main() {
    println!("cargo:rerun-if-changed=src/input.c");
    let toolkit = pkg_config::Config::new()
        .atleast_version("2.54.6")
        .cargo_metadata(false)
        .probe("webkitgtk-6.0")
        .expect("WebKitGTK 6.0 development files are required.");
    cc::Build::new()
        .file("src/input.c")
        .includes(toolkit.include_paths)
        .compile("mellow_input");
}
