#!/usr/bin/env python3
"""Stage uBlock Origin 1.78.0 for the offline Linux upgrade test."""

import argparse
import json
import os
import re
import shutil
import subprocess as sp
import tempfile
from pathlib import Path

from build import HERE, REPO, digest, download, verify, verify_prepared
from bundle import build_helper, stage_bundle, verify_runtime

PRIOR = {
    "url": "https://github.com/gorhill/uBlock/releases/download/1.78.0/uBlock0_1.78.0.chromium.zip",
    "sha256": "7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e",
}
TREE = "5a28d8812739f6e7da3c3ab5a6ab96478f1475a531ab6f06b4208fd30b340414"


def replace_once(path, before, after):
    text = path.read_text()
    if text.count(before) != 1:
        raise ValueError(f"Check the extension version pins in {path}.")
    path.write_text(text.replace(before, after))


def prior_runtime(work, scratch):
    # Recompile one translation unit on a private copy of the object tree.
    # Ninja sees its original paths. Only the copy is writable inside bwrap.
    src = work / "src"
    base = src / "out/Mellow"
    clone = scratch / "Mellow"
    original = digest(base / "libcef.so")
    sp.run(["cp", "-a", "--reflink=auto", base, clone], check=True)
    source = src / "extensions/browser/manifest_v2_util.cc"
    copy = scratch / source.name
    shutil.copyfile(source, copy)
    replace_once(
        copy,
        'extension.version().GetString() == "1.78.2"',
        'extension.version().GetString() == "1.78.0"',
    )
    sp.run(
        [
            "bwrap", "--unshare-net", "--die-with-parent",
            "--ro-bind", "/", "/", "--tmpfs", "/tmp", "--dev", "/dev", "--proc", "/proc",
            "--ro-bind", work, work, "--bind", clone, base, "--ro-bind", copy, source,
            "--setenv", "GIT_CEILING_DIRECTORIES", work,
            "--setenv", "PATH", f"{src}/buildtools/linux64:{os.environ['PATH']}",
            "--setenv", "TMPDIR", "/tmp", "--setenv", "PYTHONDONTWRITEBYTECODE", "1",
            "--chdir", src, "ninja", "-C", "out/Mellow", "-j", "6", "libcef",
        ],
        check=True,
    )
    verify(base / "libcef.so", original)
    verify_prepared(work)
    if digest(clone / "libcef.so") == original:
        raise ValueError("Ninja didn’t rebuild the earlier CEF library.")
    verify_runtime(src, clone)
    return clone


def prior_helper(scratch):
    # The shipping binary always accepts exactly one version. Build another
    # crate in a separate Cargo target directory for the earlier pin.
    crate = scratch / "cef"
    manifest = crate / "Cargo.toml"
    shutil.copytree(HERE.parent / "src", crate / "src")
    for name in ("Cargo.toml", "Cargo.lock", "experimental/observe.rs"):
        (crate / name).parent.mkdir(exist_ok=True)
        shutil.copyfile(HERE.parent / name, crate / name)
    for dependency in ("blocking", "surface"):
        replace_once(
            manifest, f'"../../crates/{dependency}"',
            json.dumps(str(REPO / "crates" / dependency)),
        )
    pin = crate / "src/ubo/package.rs"
    fingerprint = re.search(
        r"const FINGERPRINT: \[u8; 32\] = \[[^]]+\];", pin.read_text()
    )
    if fingerprint is None:
        raise ValueError("Check the Chromium extension fingerprint.")
    replace_once(pin, fingerprint[0], f"const FINGERPRINT: [u8; 32] = {list(bytes.fromhex(TREE))};")
    replace_once(pin, "14_997_995", "14_961_785")
    replace_once(pin, "1.78.2", "1.78.0")
    # Keep this older package unusable outside the loopback rehearsal.
    replace_once(
        pin, "let mut package = Package::default();",
        """ensure!(root == Path::new("/prior/mellow-ublock"));
    let interfaces = fs::read_to_string("/proc/net/dev")?;
    let devices: Vec<_> = interfaces.lines()
        .filter_map(|s| s.split_once(':').map(|(name, _)| name.trim())).collect();
    ensure!(devices == ["lo"]);
    let mut package = Package::default();""",
    )
    return build_helper(crate, REPO / "target/cef-ubo-prior")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=REPO / "target/cef-ubo")
    parser.add_argument("--archive", type=Path)
    parser.add_argument(
        "--destination", type=Path, default=REPO / "target/upgrade-fixture/ubo-1.78.0"
    )
    args = parser.parse_args()
    if os.getuid() == 0:
        parser.error("Build this fixture under an unprivileged user account.")
    dest = args.destination
    if dest.exists() or dest.is_symlink():
        parser.error(f"Choose a new directory. {dest} already exists.")
    os.umask(0o077)
    work = args.work.resolve()
    verify_prepared(work)
    src = work / "src"
    verify_runtime(src, src / "out/Mellow")
    archive = args.archive or download(work / "cache", PRIOR)
    verify(archive, PRIOR["sha256"])
    with tempfile.TemporaryDirectory(dir=work) as private:
        scratch = Path(private)
        runtime = prior_runtime(work, scratch)
        helper = prior_helper(scratch)
        stage_bundle(src, runtime, archive, helper, dest)


if __name__ == "__main__":
    main()
