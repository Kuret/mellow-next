#!/usr/bin/env python3
"""Stage a private uBlock Origin experiment outside the standard Linux build."""

import argparse
import os
import shutil
import subprocess as sp
import tempfile
import zipfile
from pathlib import Path

from build import HERE, REPO, SOURCES, VERSION, download, verify, verify_prepared

EXTENSION = {
    "url": "https://github.com/gorhill/uBlock/releases/download/1.78.2/uBlock0_1.78.2.chromium.zip",
    "sha256": "2473a5c2dea1258df5e509a0ae952d605c970ceaa22170e9e6e3e01fd97a8863",
}
RUNTIME = (
    "libcef.so",
    "chrome_100_percent.pak",
    "chrome_200_percent.pak",
    "resources.pak",
    "icudtl.dat",
    "v8_context_snapshot.bin",
    "libEGL.so",
    "libGLESv2.so",
    "libvk_swiftshader.so",
    "libvulkan.so.1",
    "vk_swiftshader_icd.json",
)


def bundle(work, archive, destination):
    if destination.exists() or destination.is_symlink():
        raise ValueError(f"Choose a new directory. {destination} already exists.")
    verify_prepared(work)
    src = work / "src"
    runtime = src / "out/Mellow"
    verify_runtime(src, runtime)
    if archive is None:
        archive = download(work / "cache", EXTENSION)
    verify(archive, EXTENSION["sha256"])
    helper = build_helper(HERE.parent, REPO / "target/cef-ubo-helper")
    stage_bundle(src, runtime, archive, helper, destination)


def verify_runtime(src, runtime):
    version = f'#define CEF_VERSION "{SOURCES["cef"]["version"]}"'
    if version not in (src / VERSION).read_text().splitlines():
        raise ValueError("Unexpected CEF version")
    symbols = sp.check_output(
        ["nm", "-D", "--defined-only", runtime / "libcef.so"], text=True
    )
    required = {"cef_mellow_blocker_status_v2", "cef_mellow_background_v1"}
    if not required.issubset(symbols.split()):
        raise ValueError("Build the experimental CEF first.")


def build_helper(crate, cargo):
    # Use a separate Cargo output directory. Neither the stock helper nor
    # the official SDK's runtime files should be replaced.
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(cargo)
    env.setdefault("CEF_PATH", str(REPO / "target/cef/sdk"))
    sp.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "--manifest-path",
            crate / "Cargo.toml",
            "--features",
            "experimental-ubo",
            "--bin",
            "mellowcef",
        ],
        env=env,
        cwd=REPO,
        check=True,
    )

    return cargo / "release/mellowcef"


def stage_bundle(src, runtime, archive, helper, destination):
    destination.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        stage = Path(tmp) / "bundle"
        stage.mkdir()
        with zipfile.ZipFile(archive) as addon:
            addon.extractall(stage)
        (stage / "uBlock0.chromium").rename(stage / "mellow-ublock")
        for name in RUNTIME:
            shutil.copyfile(runtime / name, stage / name)
        credits = runtime / "gen/components/resources/about_credits.html"
        if credits.stat().st_size < 100_000 or b"sample credits page" in credits.read_bytes():
            raise ValueError("Rebuild CEF with generate_about_credits enabled.")
        shutil.copyfile(credits, stage / "CREDITS.html")
        shutil.copyfile(src / "cef/LICENSE.txt", stage / "LICENSE.txt")
        shutil.copyfile(src / "LICENSE", stage / "Chromium-LICENSE.txt")
        locales = stage / "locales"
        locales.mkdir()
        for pak in (runtime / "locales").glob("*.pak"):
            shutil.copyfile(pak, locales / pak.name)
        if not (locales / "en-US.pak").is_file():
            raise ValueError("English language resources are missing.")
        shutil.copy(helper, stage)
        stage.rename(destination)
    print(destination / "mellowcef")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=REPO / "target/cef-ubo")
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--destination", type=Path)
    args = parser.parse_args()
    if os.getuid() == 0:
        parser.error("Stage the experiment under an unprivileged user account.")
    os.umask(0o077)
    work = args.work.resolve()
    bundle(work, args.archive, args.destination or work / "bundle")


if __name__ == "__main__":
    main()
