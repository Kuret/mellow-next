use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{env, fs, io::Read, path::PathBuf};

#[cfg(feature = "webkit")]
mod webkit;

fn main() {
    let pin = "../../resources/ublock/pin.json";
    println!("cargo:rerun-if-changed={pin}");
    let metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(pin).expect("resource pin")).expect("valid resource pin");
    let hash = metadata["library_sha256"]
        .as_str()
        .expect("library SHA-256");
    assert!(
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    println!("cargo:rustc-env=MELLOW_LIBRARY_SHA256={hash}");
    // Never download or compile third-party data on a user's first navigation.
    let mut set = FilterSet::new(false);
    #[cfg(feature = "webkit")]
    let mut requests = FilterSet::new(true);
    for (name, expected) in [
        (
            "easylist",
            "eada0422e94fa9b07d689cfb402c5fb3245c1e8bbba9ccc2b60413a49632beb9",
        ),
        (
            "easyprivacy",
            "757d34011312526f558fd731bbaac145293306b46c3680b68afe774a8ee46106",
        ),
    ] {
        let path = format!("data/{name}.txt.gz");
        println!("cargo:rerun-if-changed={path}");
        let mut list = String::new();
        GzDecoder::new(fs::File::open(path).unwrap())
            .take(8 * 1024 * 1024)
            .read_to_string(&mut list)
            .unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(list.as_bytes())), expected);
        #[cfg(feature = "webkit")]
        requests.add_filter_list(
            list.clone(),
            ParseOptions {
                rule_types: adblock::lists::RuleTypes::NetworkOnly,
                ..Default::default()
            },
        );
        set.add_filter_list(list, ParseOptions::default());
    }
    let engine = Engine::new_with_filter_set(set);
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(output.join("rules.dat"), engine.serialize()).unwrap();
    #[cfg(feature = "webkit")]
    webkit::compile(requests, &output);
}
