use std::{env, path::Path, process::Command};

mod revision;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir("../..")
        .args(args)
        .output()
        .ok()?;
    output.status.success().then_some(())?;
    Some(String::from_utf8(output.stdout).ok()?.trim().into())
}

fn checkout() -> Option<String> {
    // An extracted kit can live inside an unrelated checkout.
    let root = Path::new("../..");
    if !root.join(".git").exists() {
        return None;
    }
    let watch = |name| {
        if let Some(path) = git(&["rev-parse", "--git-path", name]) {
            let path = root.join(path);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    };
    watch("HEAD");
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch(&branch);
        watch("packed-refs");
    }
    git(&["rev-parse", "--verify", "HEAD"])
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=revision.rs");
    println!("cargo:rerun-if-changed=revision");
    println!("cargo:rerun-if-env-changed=MELLOW_BUILD_REVISION");
    // A Git archive carries its own source revision. The isolated Linux
    // builder receives just the revision, never the repository metadata.
    let archive = include_str!("revision").trim();
    let revision = if let Some(id) = revision::short(archive) {
        id.to_owned()
    } else if let Ok(value) = env::var("MELLOW_BUILD_REVISION") {
        revision::short(&value)
            .expect("Invalid source revision")
            .to_owned()
    } else {
        checkout()
            .as_deref()
            .and_then(revision::short)
            .unwrap_or("local")
            .to_owned()
    };
    println!("cargo:rustc-env=MELLOW_SOURCE={revision}");
}
