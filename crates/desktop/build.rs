fn main() {
    icons();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../artwork/windows.rc");
        println!("cargo:rerun-if-changed=../../artwork/mellow.ico");
        embed_resource::compile("../../artwork/windows.rc", embed_resource::NONE)
            .manifest_required()
            .expect("Mellow icon");
    }
}
fn icons() {
    use std::{env, fs, path::PathBuf};
    let root =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../artwork/lucide");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "svg"))
        .collect::<Vec<_>>();
    files.sort_by_cached_key(|path| path.file_stem().unwrap().to_os_string());
    let mut data = String::from("static ICONS: &[(&str, &[u8])] = &[\n");
    for file in files {
        let name = file.file_stem().unwrap().to_str().unwrap();
        data.push_str(&format!("({name:?},include_bytes!({file:?})),\n"));
    }
    data.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("icons.rs"),
        data,
    )
    .unwrap();
}
