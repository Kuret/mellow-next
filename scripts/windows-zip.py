#!/usr/bin/env python3
"""Package the Windows browser with the CEF sandbox bootstrap and its runtime."""

import argparse
import hashlib
import os
import re
import runpy
import sys
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import password_package

WEB = re.search(
    rb'pub const WEB_PROTOCOL: &str = "([a-zA-Z0-9._-]+)"',
    (ROOT / "crates/surface/src/web.rs").read_bytes(),
)[1]
# The bootstrap requires the same signer on chrome_elf and the host DLL.
# The unsigned preview uses one complete x64 minimal distribution. The
# separately signed runtime is incompatible even at the same ABI version.
SDK = runpy.run_path(str(ROOT / "scripts/cef_sdk.py"))
CEF = SDK["pins"]()
CHROMIUM = CEF["windows64"]["files"]
PREFIX = "cef/"
LOCALE = re.compile(
    PREFIX + r"locales/[a-z]{2,3}(?:-[a-zA-Z0-9]+)?(?:_(?:FEMININE|MASCULINE|NEUTER))?\.pak"
)
EXECUTABLES = ("mellow-desktop.exe", "mellow-lab.exe", "mellow-relay.exe")
# Ours. Everything else in the folder comes from the pinned distribution.
HELPER = ("mellowcef.dll", "mellowcef.exe.manifest")
RUNTIME = (*HELPER, *(name for name in CHROMIUM if name != SDK["LOCALES"]))


SHADERS = [
    f"{module}_{stage}.cso"
    for module in (
        "quad",
        "opaque_quad",
        "shadow",
        "path_tile",
        "underline",
        "monochrome_sprite",
        "subpixel_sprite",
        "polychrome_sprite",
    )
    for stage in ("vs", "ps")
]


DEMO = b'@echo off\r\n"%~dp0mellow-lab.exe" demo 2\r\nif errorlevel 1 pause\r\n'
BLOCKER = runpy.run_path(str(ROOT / "scripts/blocker_files.py"))
LADYBIRD = runpy.run_path(str(ROOT / "scripts/windows-ladybird.py"))


def credits():
    files = {}
    files["credits/lucide-license.txt"] = ROOT / "artwork/lucide/LICENSE"
    files["credits/gpui-windows.txt"] = ROOT / "vendor/gpui_renderer_d3d11/LICENSE-APACHE"
    files["credits/adaway.txt"] = ROOT / "crates/address/data/adaway.txt"
    for name in ("NOTICE.txt", "MPL-2.0.txt", "easylist.txt.gz", "easyprivacy.txt.gz"):
        files[f"credits/{name}"] = ROOT / "crates/blocking/data" / name
    return files


def chromium_files():
    return {PREFIX + name for name in RUNTIME} | {PREFIX + "locales/en-US.pak"}


def verify_chromium(package, desktop, *, unsigned=True):
    """Accept one Chromium: the pinned CEF with the helper of this checkout."""
    names = package.namelist()
    if any(name.casefold().startswith("cef-ubo/") for name in names):
        raise ValueError("The Windows ZIP contains two Chromium runtimes.")
    files = {name for name in names if name.casefold().startswith(PREFIX)}
    required = chromium_files()
    if missing := required - files:
        raise ValueError(f"The Windows ZIP is missing {min(missing)}.")
    if extra := {name for name in files - required if not LOCALE.fullmatch(name)}:
        raise ValueError(f"Unexpected Chromium file {min(extra)}.")
    for name in files:
        if not package.getinfo(name).file_size:
            raise ValueError(f"{name} is empty.")
    helper = package.read(PREFIX + "mellowcef.dll")
    if b"RunWinMain" not in helper:
        raise ValueError("The sandbox entry point is missing.")
    if WEB not in helper or WEB not in desktop:
        raise ValueError(
            "Rebuild both the desktop browser and its CEF helper from this checkout."
        )

    def digest(name):
        with package.open(PREFIX + name) as source:
            return hashlib.file_digest(source, "sha256").hexdigest()

    actual = {name: digest(name) for name in RUNTIME if name not in HELPER}
    languages = (name.removeprefix(PREFIX) for name in files if LOCALE.fullmatch(name))
    actual[SDK["LOCALES"]] = SDK["locales_digest"]({name: digest(name) for name in languages})
    for name, value in actual.items():
        # Signing changes the programs. Their signatures are checked instead.
        if value != CHROMIUM[name] and (unsigned or not name.endswith((".exe", ".dll"))):
            raise ValueError(
                f"{name} doesn’t match the x64 minimal distribution of CEF {CEF['version']}."
            )


def verify_blocker(package):
    BLOCKER["check"]({
        name: BLOCKER["digest"](package.open(name)) for name in package.namelist()
        if name.casefold().startswith("blocking/")
    })


def verify_apk_blocker(package):
    """The Android app has the same files as assets, and its own Gecko blocker."""
    names = package.namelist()
    # Match the asset paths and sorted digest index emitted by Gradle.
    # Android's asset merger would decompress .gz without the .dat suffix.
    prefix = "assets/blocking/"
    files = {}
    for asset in package.infolist():
        if not asset.filename.startswith(prefix):
            continue
        name = asset.filename.removeprefix(prefix)
        if name in files or asset.filename != asset.orig_filename:
            raise ValueError(f"Unexpected file {asset.filename}.")
        files[name] = BLOCKER["digest"](package.open(asset))
    index = files.pop("index.txt", None)
    normalized = {}
    for name, digest in files.items():
        if name.endswith(".gz"):
            raise ValueError(f"Unexpected file {name}.")
        logical = name[:-4] if name.endswith(".gz.dat") else name
        normalized["blocking/" + logical] = digest
    BLOCKER["check"](normalized)
    expected = "".join(
        f"{digest}  {name.removeprefix('blocking/')}\n"
        for name, digest in sorted(normalized.items())
    )
    if index != hashlib.sha256(expected.encode()).hexdigest():
        raise ValueError("blocking/index.txt isn’t from this checkout. Build the package again.")
    if not any(name.startswith("assets/blocker/") for name in names):
        raise ValueError("The Android app is missing its blocker for Gecko.")
    if any(name.casefold().endswith(".xpi") for name in names):
        raise ValueError("The Android app still contains a browser add-on.")


def verify_shaders(desktop, folder):
    """Match the pinned GPUI D3D11 renderer's eight vertex + pixel programs."""
    executable = desktop.read_bytes()
    for name in SHADERS:
        code = (folder / name).read_bytes()
        if not code.startswith(b"DXBC") or code not in executable:
            raise ValueError(f"The desktop binary is missing a matching compiled shader for {name}.")


def verify_ladybird(desktop, helper):
    # Rust formats the mode at launch and stores these fragments separately.
    for marker in (WEB, b"-ladybird-session-2", b"-ladybird-view-2"):
        if marker not in desktop or marker not in helper:
            raise ValueError("Rebuild Mellow Next with Ladybird enabled.")


def verify_ladybird_archive(package, desktop):
    names = {name for name in package.namelist() if name.casefold().startswith("ladybird/")}
    if names != {"ladybird/" + name for name in LADYBIRD["RUNTIME"]}:
        raise ValueError("A personal package is missing files or contains unexpected files.")
    verify_ladybird(desktop, package.read("mellow-ladybird-browser.exe"))
    for name in names:
        with package.open(name) as source:
            LADYBIRD["verify"](name.removeprefix("ladybird/"), source)


def package(binaries, bundle, sdk, destination, *, trial=False, gecko=None, ladybird=None):
    # Allowlist the inputs. Lab data, profiles and build caches stay out of the archive.
    passwords = password_package.enabled(trial=trial)
    if trial:
        files = {"Mellow-Next.exe": binaries / "mellow-desktop.exe"}
    else:
        files = {name: binaries / name for name in EXECUTABLES}
    if ladybird:
        if trial:
            raise ValueError("Ladybird is only available in a personal Windows build.")
        name = "mellow-ladybird-browser.exe"
        files[name] = binaries / name
        verify_ladybird(files["mellow-desktop.exe"].read_bytes(), files[name].read_bytes())
        files.update(LADYBIRD["package_files"](ladybird))
    files.update(credits())
    files.update(BLOCKER["files"]())
    if gecko is not None:
        renderer = runpy.run_path(str(ROOT / "helpers/gecko/build.py"))
        files.update(renderer["package_files"]("windows", gecko))
    desktop = (binaries / EXECUTABLES[0]).read_bytes()
    notices = ("LICENSE.txt", "CREDITS.html")
    files.update({PREFIX + name: bundle / name for name in RUNTIME if name not in notices})
    files.update({PREFIX + name: sdk / name for name in notices})
    files.update({f"{PREFIX}locales/{p.name}": p for p in (bundle / "locales").glob("*.pak")})
    for name, path in files.items():
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing package file {name}")

    destination.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as stage:
        if passwords:
            files.update(password_package.stage(Path(stage), "windows", "amd64", desktop=desktop))
        archive = Path(stage) / "build.zip"
        with ZipFile(archive, "x", ZIP_DEFLATED, compresslevel=4) as output:
            for name, path in sorted(files.items()):
                output.write(path, name)
            if not trial:
                output.writestr("Demo.cmd", DEMO)
        with ZipFile(archive) as check:
            corrupt = check.testzip()
            if corrupt:
                raise ValueError(f"Damaged ZIP entry {corrupt}")
            verify_chromium(check, desktop)
            verify_blocker(check)
            password_package.check_zip(check, desktop)
        os.replace(archive, destination)
    print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--trial",
        action="store_true",
        help="package Mellow-Next.exe with CEF for the two-device test",
    )
    parser.add_argument(
        "binaries", type=Path, help="directory with the release executables"
    )
    parser.add_argument(
        "bundle", type=Path, help="directory produced by bundle-cef-app"
    )
    parser.add_argument(
        "sdk", type=Path, help="matching CEF distribution with third-party notices"
    )
    parser.add_argument("destination", type=Path, help="output ZIP file")
    parser.add_argument(
        "--gecko",
        type=Path,
        help="include the staged Windows Gecko renderer",
    )
    parser.add_argument(
        "--ladybird",
        type=Path,
        help="include the verified Ladybird runtime from this directory",
    )
    parser.add_argument(
        "--shaders",
        type=Path,
        help="verify the Windows shader objects in a cross-built desktop binary",
    )
    args = parser.parse_args()
    if args.shaders is not None:
        verify_shaders(args.binaries / EXECUTABLES[0], args.shaders)
    package(
        args.binaries,
        args.bundle,
        args.sdk,
        args.destination,
        trial=args.trial,
        gecko=args.gecko,
        ladybird=args.ladybird,
    )
