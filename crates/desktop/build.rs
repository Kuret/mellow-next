fn main() {
    icons();
    release();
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
// Trust and distribution are set at build time. The launched application
// must never substitute a server or a key from a link, profile or relay.
fn release() {
    use std::{env, fs, path::PathBuf};
    const KEYS: [&str; 4] = [
        "MELLOW_RELEASE_ROOT",
        "MELLOW_RELEASE_URL",
        "MELLOW_RELEASE_CHANNEL",
        "MELLOW_RELEASE_BUILD",
    ];
    for key in KEYS.into_iter().chain(["MELLOW_TRIAL"]) {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("release.rs");
    if KEYS.iter().all(|key| env::var_os(key).is_none()) {
        fs::write(out, "None").unwrap();
        return;
    }
    assert!(
        env::var_os("MELLOW_TRIAL").is_none(),
        "Paired trials cannot use the personal release channel."
    );
    let [path, url, track, id] =
        KEYS.map(|key| env::var(key).unwrap_or_else(|_| panic!("Set {key} for this release.")));
    let channel = match track.as_str() {
        "preview" => "Preview",
        "stable" => "Stable",
        _ => panic!("Use preview or stable for MELLOW_RELEASE_CHANNEL."),
    };
    let number = id
        .parse::<std::num::NonZeroU64>()
        .expect("Use a positive build number.");
    assert_eq!(id, number.to_string());
    let base = url::Url::parse(&url).expect("Invalid release address.");
    assert!(
        base.scheme() == "https"
            && base.host().is_some()
            && base.path().ends_with('/')
            && base
                .path()
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/-._".contains(&c))
            && base.username().is_empty()
            && base.password().is_none()
            && base.query().is_none()
            && base.fragment().is_none(),
        "Use a public HTTPS directory without credentials."
    );
    let path = PathBuf::from(&path);
    assert!(
        path.is_absolute(),
        "Use an absolute path for the public TUF root."
    );
    println!("cargo:rerun-if-changed={}", path.display());
    let raw = fs::read_to_string(path).expect("Missing public TUF root.");
    let root: serde_json::Value = serde_json::from_str(&raw).expect("Invalid root metadata.");
    assert!(
        raw.len() <= 1024 * 1024
            && root["signed"]["_type"] == "root"
            && root["signatures"].as_array().is_some_and(|s| !s.is_empty())
            && root["signed"]["keys"]
                .as_object()
                .is_some_and(|keys| !keys.is_empty()
                    && keys.values().all(|k| {
                        let value = &k["keyval"];
                        value["public"].is_string() && value.get("private").is_none()
                    })),
        "Choose signed public TUF root metadata."
    );
    fs::write(out,format!("Some(Distribution {{ channel: Channel::{channel}, build: {number}, base: {url:?}, root: {raw:?} }})")).unwrap();
}
