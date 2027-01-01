#!/usr/bin/env python3
"""Package the Windows browser with the CEF sandbox bootstrap and its runtime."""

import argparse
import hashlib
import json
import os
import re
import runpy
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
WEB = re.search(
    rb'pub const WEB_PROTOCOL: &str = "([a-zA-Z0-9._-]+)"',
    (ROOT / "crates/surface/src/web.rs").read_bytes(),
)[1]
# The bootstrap requires the same signer on chrome_elf and the host DLL.
# The unsigned preview uses one complete x64 minimal distribution. The
# separately signed runtime is incompatible even at the same ABI version.
CEF = json.loads((ROOT / "helpers/cef/sdk.json").read_text())
MINIMAL = {
    name: digest
    for name, digest in CEF["windows64"]["files"].items() if name.endswith((".exe", ".dll"))
}
EXECUTABLES = ("mellow-desktop.exe", "mellow-lab.exe", "mellow-relay.exe")
RUNTIME = (
    "mellowcef.exe",
    "mellowcef.exe.manifest",
    "mellowcef.dll",
    "libcef.dll",
    "chrome_elf.dll",
    "chrome_100_percent.pak",
    "chrome_200_percent.pak",
    "d3dcompiler_47.dll",
    "dxcompiler.dll",
    "icudtl.dat",
    "resources.pak",
    "v8_context_snapshot.bin",
    "vk_swiftshader.dll",
    "vk_swiftshader_icd.json",
    "vulkan-1.dll",
)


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
LADYBIRD = runpy.run_path(str(ROOT / "scripts/windows-ladybird.py"))
UBO = runpy.run_path(str(ROOT / "scripts/windows-ubo.py"))


def credits():
    files = {}
    files["credits/lucide-license.txt"] = ROOT / "artwork/lucide/LICENSE"
    files["credits/gpui-windows.txt"] = ROOT / "vendor/gpui_renderer_d3d11/LICENSE-APACHE"
    files["credits/adaway.txt"] = ROOT / "crates/address/data/adaway.txt"
    for name in ("NOTICE.txt", "MPL-2.0.txt", "easylist.txt.gz", "easyprivacy.txt.gz"):
        files[f"credits/{name}"] = ROOT / "crates/blocking/data" / name
    return files


def verify_browser(desktop, dll):
    helper = dll.read_bytes()
    if b"RunWinMain" not in helper:
        raise ValueError("The sandbox entry point is missing.")

    # The patched runtime's DLL also exports RunWinMain and speaks the same
    # protocol. It cannot run with the unmodified CEF in this ZIP.
    if b"cef_mellow_blocker_status_v2" in helper:
        raise ValueError("Use the standard helper with the standard CEF runtime.")
    if WEB not in helper or WEB not in desktop.read_bytes():
        raise ValueError(
            "Rebuild both the desktop browser and its CEF helper from this checkout."
        )


def verify_runtime(bundle):
    for name, expected in MINIMAL.items():
        digest = hashlib.sha256()
        with (bundle / name).open("rb") as source:
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                digest.update(chunk)
        if digest.hexdigest() != expected:
            raise ValueError(f"{name} doesn’t match the x64 minimal distribution of CEF {CEF['version']}.")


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


def package(
    binaries, bundle, sdk, destination, *, trial=False, gecko=None, ladybird=None,
    ubo_work=None, ubo_helper=None, ubo_extension=None,
):
    # Allowlist the inputs. Lab data, profiles and build caches stay out of the archive.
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
    if gecko is not None:
        renderer = runpy.run_path(str(ROOT / "helpers/gecko/build.py"))
        files.update(renderer["package_files"]("windows", gecko))
    desktop = (binaries / EXECUTABLES[0]).read_bytes()
    # A ZIP has one Chromium. A development build without the patched
    # runtime ships stock CEF, which uses the built-in blocker.
    patched = bool(ubo_work or ubo_helper or ubo_extension or UBO["enabled"](desktop))
    if patched:
        if not (ubo_work and ubo_helper and UBO["enabled"](desktop)):
            raise ValueError(
                "Build the desktop with bundled-ubo and supply both the patched Chromium runtime and its helper."
            )
        if WEB not in desktop:
            raise ValueError(
                "Rebuild both the desktop browser and its CEF helper from this checkout."
            )
        files.update(UBO["package_files"](
            ubo_work, ubo_helper, bundle / "mellowcef.exe.manifest", RUNTIME, WEB
        ))
        ubo_extension = UBO["extension"](ubo_work, ubo_extension)
    else:
        files.update({f"cef/{name}": bundle / name for name in RUNTIME})
        files.update(
            {f"cef/{name}": sdk / name for name in ("LICENSE.txt", "CREDITS.html")}
        )
        files.update(
            {f"cef/locales/{p.name}": p for p in (bundle / "locales").glob("*.pak")}
        )
        if "cef/locales/en-US.pak" not in files:
            raise ValueError("The CEF locale files are missing.")
    for name, path in files.items():
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing package file {name}")
    if not patched:
        verify_runtime(bundle)
        verify_browser(binaries / EXECUTABLES[0], files["cef/mellowcef.dll"])

    destination.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as stage:
        archive = Path(stage) / "build.zip"
        with ZipFile(archive, "x", ZIP_DEFLATED, compresslevel=4) as output:
            for name, path in sorted(files.items()):
                output.write(path, name)
            if ubo_extension:
                UBO["write_extension"](output, ubo_extension)
            if not trial:
                output.writestr("Demo.cmd", DEMO)
        with ZipFile(archive) as check:
            corrupt = check.testzip()
            if corrupt:
                raise ValueError(f"Damaged ZIP entry {corrupt}")
            UBO["verify_archive"](check, desktop, RUNTIME, WEB)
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
        help="include the staged Windows Gecko renderer with signed uBlock Origin",
    )
    parser.add_argument(
        "--ladybird",
        type=Path,
        help="include the verified Ladybird runtime from this directory",
    )
    parser.add_argument("--ubo-work", type=Path, help="build directory of the patched Chromium runtime")
    parser.add_argument("--ubo-helper", type=Path, help="matching mellowcef.dll")
    parser.add_argument("--ubo-extension", type=Path, help="cached uBlock Origin archive")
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
        ubo_work=args.ubo_work,
        ubo_helper=args.ubo_helper,
        ubo_extension=args.ubo_extension,
    )
