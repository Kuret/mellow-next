#!/usr/bin/env python3
"""Package a private Apple source snapshot and its matching Xcode-only iOS project."""

import os
import platform
import re
import shutil
import stat
import subprocess as sp
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = "Mellow-Next-Apple-source.zip"
IOS = "Mellow-Next-iOS.zip"
LIB = "libmellow_session.a"
SLICES = {
    "aarch64-apple-ios": ("arm64", "iphoneos"),
    "aarch64-apple-ios-sim": ("arm64", "iphonesimulator"),
    "x86_64-apple-ios": ("x86_64", "iphonesimulator"),
}


def run(*args, **kwargs):
    sp.run(args, check=True, **kwargs)


def output(*args, **kwargs):
    return sp.check_output(args, text=True, **kwargs).strip()


def require(value, message):
    if not value:
        raise ValueError(message)


def snapshot(root, destination):
    # git archive includes no lab profiles, untracked data or source changes
    # after the selected commit. Build from the same material that we ship.
    revision = output("git", "rev-parse", "HEAD", cwd=root)
    run(
        "git",
        "archive",
        "--prefix=Mellow-Next/",
        "--format=zip",
        "-o",
        destination,
        revision,
        cwd=root,
    )
    with zipfile.ZipFile(destination) as package:
        for entry in package.infolist():
            parts = Path(entry.filename).parts
            require(
                parts
                and parts[0] == "Mellow-Next"
                and not set(parts).intersection(
                    {
                        "..",
                        ".git",
                        ".lab",
                        "target",
                        "xcuserdata",
                        "DerivedData",
                        ".gradle",
                    }
                ),
                "Unexpected path in the Apple source archive.",
            )
            require(
                not stat.S_ISLNK(entry.external_attr >> 16),
                "Unexpected link in the source archive.",
            )
            require(
                not entry.filename.endswith(
                    (
                        ".mellow.json",
                        ".sqlite",
                        ".keystore",
                        ".p12",
                        "setup-code.txt",
                        "recovery-code.txt",
                        "local.properties",
                    )
                ),
                "The source commit contains local settings or private files.",
            )
        package.extractall(destination.parent)
    return revision, destination.parent / "Mellow-Next"


def check_platform(lines, sdk):
    expected = {"iphoneos": {"2", "ios"}, "iphonesimulator": {"7", "iossimulator"}}
    # The Rust standard library can use a lower minimum deployment target.
    # An arm64 device object and an arm64 simulator object are not interchangeable.
    platforms = set()
    minimums = set()
    for line in lines:
        words = line.lower().split()
        if words[:1] == ["platform"]:
            platforms.add(words[1])
        if words[:1] == ["minos"]:
            minimums.add(tuple(int(part) for part in words[1].split(".")))
        if words[:2] in (
            ["cmd", "lc_version_min_macosx"],
            ["cmd", "lc_version_min_watchos"],
            ["cmd", "lc_version_min_tvos"],
        ):
            raise ValueError("Wrong deployment platform in iOS archive.")
    require(
        platforms and platforms <= expected[sdk],
        f"Wrong platform for {sdk}: {platforms}",
    )
    require(
        minimums and max(minimums) <= (17, 0, 0),
        f"Unexpected deployment target for {sdk}.",
    )


def check_slice(archive, arch, sdk, symbols):
    if platform.system() == "Darwin":
        dump = ["xcrun", "otool", "-l"]
        nm = ["xcrun", "nm", "-gUj"]
        lipo = ["xcrun", "lipo"]
    else:
        dump = ["llvm-objdump", "--macho", "--private-headers"]
        nm = ["llvm-nm", "--defined-only", "-gj"]
        lipo = ["llvm-lipo"]
    require(output(*lipo, "-archs", archive) == arch, f"Unexpected CPU for {sdk}.")
    with sp.Popen([*dump, archive], text=True, stdout=sp.PIPE) as headers:
        check_platform(headers.stdout, sdk)
    require(headers.returncode == 0, "Could not read Mach-O headers.")
    exported = set(output(*nm, archive).splitlines())
    missing = symbols - exported
    require(
        not missing, f"{len(missing)} native entry points are missing from {archive.name}."
    )
    print(f"{sdk} {arch}: verified {len(symbols)} native entry points", flush=True)


def bindings(source, core, target, env):
    run(
        "cargo",
        "build",
        "--locked",
        "-p",
        "mellow-session",
        "-p",
        "mellow-bindgen",
        "--features",
        "mellow-session/apple-webkit",
        cwd=source,
        env=env,
    )
    library = "libmellow_session." + (
        "dylib" if platform.system() == "Darwin" else "so"
    )
    run(
        target / "debug/mellow-bindgen",
        "generate",
        "--library",
        target / "debug" / library,
        "--language",
        "swift",
        "--out-dir",
        core,
        "--no-format",
        cwd=source,
        env=env,
    )
    (core / "MellowCoreFFI.modulemap").rename(core / "module.modulemap")
    header = (core / "MellowCoreFFI.h").read_text()
    symbols = set(re.findall(r"\b((?:uniffi|ffi)_mellow_session_\w+)\(", header))
    require(
        {
            "uniffi_mellow_session_fn_free_session",
            "uniffi_mellow_session_fn_func_webkit_filter_id",
            "uniffi_mellow_session_fn_func_webkit_request_rules",
            "uniffi_mellow_session_fn_func_webkit_cosmetic_style",
        }.issubset(symbols),
        "Missing Swift session interface.",
    )
    return {"_" + name for name in symbols}


def build(source, project, target):
    core = project / "Core"
    core.mkdir(parents=True)
    env = dict(
        os.environ, CARGO_TARGET_DIR=str(target), IPHONEOS_DEPLOYMENT_TARGET="17.0"
    )
    env.pop("MELLOW_TRIAL", None)
    env.pop("CARGO_BUILD_TARGET", None)
    symbols = bindings(source, core, target, env)
    simulators = []
    for triple, (arch, sdk) in SLICES.items():
        run(
            "cargo",
            "rustc",
            "--release",
            "--locked",
            "-p",
            "mellow-session",
            "--features",
            "apple-webkit",
            "--target",
            triple,
            "--crate-type",
            "staticlib",
            cwd=source,
            env=env,
        )
        archive = target / triple / "release" / LIB
        check_slice(archive, arch, sdk, symbols)
        directory = core / sdk
        directory.mkdir(exist_ok=True)
        if sdk == "iphoneos":
            shutil.copyfile(archive, directory / LIB)
        else:
            simulators.append(archive)

    # These two slices are both for the simulator. The device build stays separate.
    lipo = ["xcrun", "lipo"] if platform.system() == "Darwin" else ["llvm-lipo"]
    simulator = core / "iphonesimulator" / LIB
    run(*lipo, "-create", *simulators, "-output", simulator)
    require(
        set(output(*lipo, "-archs", simulator).split()) == {"arm64", "x86_64"},
        "Incomplete simulator library.",
    )
    run("ruby", "scripts/ios-project.rb", project, cwd=source)
    shutil.copyfile(source / "docs/APPLE.md", project / "README.md")


def main():
    directory = ROOT / "target/dist/apple"
    directory.mkdir(parents=True, exist_ok=True)
    target = Path(
        os.environ.get("CARGO_TARGET_DIR", ROOT / "target/apple-kit")
    ).resolve()
    with tempfile.TemporaryDirectory(dir=directory) as work:
        stage = Path(work)
        revision, source = snapshot(ROOT, stage / SOURCE)
        project = stage / "Mellow-Next-iOS"
        build(source, project, target)
        (project / "REVISION").write_text(revision + "\n")
        with zipfile.ZipFile(stage / IOS, "w", zipfile.ZIP_DEFLATED) as package:
            for path in sorted(project.rglob("*")):
                if path.is_file():
                    package.write(path, path.relative_to(stage))
        with zipfile.ZipFile(stage / IOS) as package:
            require(package.testzip() is None, "Damaged iOS kit.")
        for name in [SOURCE, IOS]:
            (stage / name).replace(directory / name)
        print(f"Apple kits for {revision} in {directory}")


if __name__ == "__main__":
    main()
