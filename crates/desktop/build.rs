fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../artwork/windows.rc");
        println!("cargo:rerun-if-changed=../../artwork/mellow.ico");
        embed_resource::compile("../../artwork/windows.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Mellow icon");
    }
}
