#!/usr/bin/env python3
"""Exercise both engines from a local Windows ZIP on a private Sway display under Wine."""

import argparse
import hashlib
import json
import os
import runpy
import shutil
import subprocess as sp
import sys
import tempfile
from pathlib import Path, PureWindowsPath
from zipfile import ZipFile

from wayland_test import ROOT, headless_display


def test_binary(suite="web", *, extension=False):
    target = "x86_64-pc-windows-gnullvm"
    result = sp.check_output(
        [
            "cargo",
            "test",
            "--target",
            target,
            "--no-run",
            "--locked",
            "-p",
            "mellow-host",
            "--test",
            suite,
            *(["--features", "extension-tests"] if extension else []),
            "--message-format=json",
        ],
        cwd=ROOT,
        env={
            **os.environ,
            "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER": "x86_64-w64-mingw32-clang",
            "CC_x86_64_pc_windows_gnullvm": "x86_64-w64-mingw32-clang",
            "AR_x86_64_pc_windows_gnullvm": "llvm-ar",
        },
        timeout=600,
    )
    (exe,) = [
        Path(event["executable"])
        for event in map(json.loads, result.splitlines())
        if event["reason"] == "compiler-artifact"
        and event["target"]["name"] == suite
        and event.get("executable")
    ]
    return exe


def extract(archive, folder, compositor=False, ubo=False):
    # The input must be our own build. Only run the packaged helpers.
    with ZipFile(archive) as source:
        prefixes = ("cef/",) if compositor else ("cef/", "gecko/")
        if ubo:
            packaging = runpy.run_path(str(ROOT / "scripts/windows-zip.py"))
            packaging["UBO"]["verify_archive"](
                source, source.read("mellow-desktop.exe"), packaging["RUNTIME"], packaging["WEB"]
            )
            prefixes += ("cef-ubo/",)
        for entry in source.namelist():
            if not entry.startswith(prefixes):
                continue
            path = PureWindowsPath(entry)
            if path.drive or ".." in path.parts or "\\" in entry or ":" in entry:
                raise ValueError(f"Unexpected Windows path {entry!r}.")
            source.extract(entry, folder)
    if compositor:
        sys.path.insert(0, str(ROOT))
        try:
            from helpers.gecko.compositor import copy_windows_for_test
        finally:
            sys.path.pop(0)
        copy_windows_for_test(folder)
    for helper in ("cef/mellowcef.exe", "gecko/firefox.exe"):
        if not (folder / helper).is_file():
            raise ValueError(f"The Windows ZIP is missing {helper}.")
    if ubo and not (folder / "cef-ubo/mellowcef.exe").is_file():
        raise ValueError("The Windows ZIP is missing Chromium + uBO.")


def stage_blocker_test(folder, helper, addon):
    """Keep these files in the disposable test prefix, outside the browser ZIP."""
    packaging = runpy.run_path(str(ROOT / "scripts/windows-zip.py"))
    packaging["verify_runtime"](folder / "cef")
    image = helper.read_bytes()
    if not all(marker in image for marker in (
        b"RunWinMain", packaging["WEB"], b"cef_mellow_blocker_status_v2",
        b"cef_mellow_background_v1",
    )):
        raise ValueError("Build the experimental Windows helper with the experimental-ubo feature.")
    expected = runpy.run_path(str(ROOT / "scripts/cef-extensions.py"))["SHA256"]
    stage = folder / "cef-ubo"
    with addon.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != expected:
            raise ValueError("Use the pinned Chromium ZIP for uBlock Origin.")
        source.seek(0)
        shutil.copytree(folder / "cef", stage)
        with ZipFile(source) as archive:
            archive.extractall(stage)
    (stage / "uBlock0.chromium").rename(stage / "mellow-ublock")
    (stage / "mellowcef.dll").write_bytes(image)


def run(
    archive,
    executable,
    directory,
    pattern,
    compositor,
    starts=None,
    x11=False,
    reopen=False,
    dedicated=False,
    stock_ubo=None,
    ubo=False,
):
    home = directory / "home"
    home.mkdir(mode=0o700, exist_ok=x11)
    prefix = directory / "wine"
    env = {
        "HOME": str(home),
        "XDG_RUNTIME_DIR": str(directory),
        "LANG": "C.UTF-8",
        "PATH": os.environ["PATH"],
        "TMPDIR": str(directory),
        "WINEPREFIX": str(prefix),
        "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "mscoree,mshtml=",
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "MELLOW_TEST_NATIVE_INSPECTOR": "1",
        "MELLOW_CEF_OSR": r"C:\Mellow\cef\mellowcef.exe",
        "MELLOW_GECKO": r"C:\Mellow\gecko\firefox.exe",
    }
    if x11:
        env.update(DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"])
    else:
        env.update(
            XDG_SESSION_TYPE="wayland", WAYLAND_DISPLAY=os.environ["WAYLAND_DISPLAY"]
        )
    if compositor:
        env["MELLOW_GECKO_COMPOSITOR"] = "1"
    if starts is not None:
        env["MELLOW_TEST_STARTS"] = str(starts)
        if reopen:
            env["MELLOW_TEST_REOPEN"] = "1"
        if dedicated:
            env["MELLOW_TEST_DEDICATED"] = "1"
    if "MELLOW_GECKO_LOG" in os.environ:
        env["MELLOW_GECKO_LOG"] = "1"
    if "VK_DRIVER_FILES" in os.environ:
        env["VK_DRIVER_FILES"] = os.environ["VK_DRIVER_FILES"]
    try:
        sp.run(["wineboot", "--init"], env=env, check=True, timeout=100)
        # Let the first-run installer finish registry and service setup before
        # the tests start in this new prefix.
        sp.run(["wineserver", "-w"], env=env, check=True, timeout=60)
        folder = prefix / "drive_c/Mellow"
        extract(archive, folder, compositor, ubo)
        shutil.copyfile(executable, folder / "test.exe")
        filters = [pattern]
        if stock_ubo or ubo:
            env["MELLOW_CEF_UBO"] = r"C:\Mellow\cef-ubo\mellowcef.exe"
        if stock_ubo:
            stage_blocker_test(folder, *stock_ubo)
            filters = [
                "chromium_stock::unavailable_extension_stops_both_launch_paths",
                "chromium_ubo::modified_extension_cannot_load_a_tab",
                "chromium_ubo::comparison_refuses_an_existing_profile",
            ]
        elif ubo:
            # A second install location exercises saved rules after an upgrade.
            shutil.copytree(folder / "cef-ubo", folder / "update")
            env["MELLOW_CEF_REPLACEMENT"] = r"C:\Mellow\update\mellowcef.exe"
            filters = ["chromium_ubo::" + name for name in (
                "cold_start", "comparison_blocks_on_first_load",
                "stock_and_extension_tabs_have_distinct_live_profiles",
                "comparison_discards_its_site_data", "comparison_refuses_an_existing_profile",
                "modified_extension_cannot_load_a_tab", "partition", "saved_profile",
                "stalled_restart_preserves_saved_data", "navigation_under_the_dashboard",
                "logger", "picker", "picker_rules_stay_in_one_partition", "typed_rule",
                "saved_filter", "saved_filter_after_update", "chromium_filter_list",
                "chromium_dynamic_rule",
            )]
        tests = sp.run(
            [
                "wine",
                r"C:\Mellow\test.exe",
                *filters,
                *(["--exact"] if stock_ubo or ubo else []),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
                "--skip",
                "https_document",
                "--skip",
                "graphics::browser_animation",
            ],
            cwd=folder,
            env=env,
            check=False,
            stdout=sp.PIPE if stock_ubo or ubo else None,
            timeout=960 if starts is None else 60 + starts * 45,
        )
        if stock_ubo or ubo:
            sys.stdout.buffer.write(tests.stdout)
        tests.check_returncode()
        if (stock_ubo or ubo) and any(
            f"test {name} ... ok".encode() not in tests.stdout for name in filters
        ):
            raise RuntimeError("The Windows test missed a uBlock Origin check.")
    finally:
        if prefix.is_dir():
            sp.run(["wineserver", "-k"], env=env, timeout=10, check=False)
            sp.run(["wineserver", "-w"], env=env, timeout=15, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    tests = parser.add_mutually_exclusive_group()
    tests.add_argument("--filter", default="", help="match part of a Rust test name")
    tests.add_argument(
        "--ubo", action="store_true", help="Test Chromium + uBO from the Windows ZIP."
    )
    tests.add_argument(
        "--stock-ubo", type=Path, nargs=2, metavar=("DLL", "UBO_ZIP"),
        help="Check that the experimental DLL refuses stock CEF before loading a page.",
    )
    tests.add_argument(
        "--starts",
        type=int,
        help="Record first-page timing for this many Chromium launches.",
    )
    tests.add_argument(
        "--gecko-starts",
        type=int,
        help="Record first-page timing for this many Gecko launches.",
    )
    tests.add_argument(
        "--color-scheme",
        action="store_true",
        help="Check that pages follow a change between light and dark.",
    )
    profiles = parser.add_mutually_exclusive_group()
    profiles.add_argument(
        "--dedicated",
        action="store_true",
        help="Open each page in a dedicated helper with temporary site data, as in a linked comparison.",
    )
    profiles.add_argument(
        "--reopen",
        action="store_true",
        help="Reuse one fresh saved test profile for every launch.",
    )
    parser.add_argument(
        "--x11", action="store_true", help="Run Wine on a private Xvfb display."
    )
    parser.add_argument(
        "--gecko-compositor",
        action="store_true",
        help="Replace the ZIP’s Gecko runtime with the local WebRender build.",
    )
    args = parser.parse_args()
    starts = args.gecko_starts if args.gecko_starts is not None else args.starts
    pattern = args.filter
    if starts is not None:
        if not 1 <= starts <= 1000 or args.gecko_compositor:
            parser.error("Choose 1 to 1,000 launches with the packaged helpers.")
        pattern = "gecko_starts" if args.gecko_starts is not None else "chromium_starts"
    elif args.reopen or args.dedicated:
        parser.error("Use --reopen or --dedicated with --starts or --gecko-starts.")
    binary = test_binary(
        "startup" if starts is not None else "color_scheme" if args.color_scheme else "web",
        extension=bool(args.stock_ubo or args.ubo)
    )
    with tempfile.TemporaryDirectory(prefix="mellow-windows-") as work:
        root = Path(work).resolve()
        with headless_display(root, 1280, 800) as start:
            if args.x11:
                from x11_test import start_x

                (root / "home").mkdir(mode=0o700)
                start_x(root, start, None, 1280, 800)
            run(
                args.archive,
                binary,
                root,
                pattern,
                args.gecko_compositor,
                starts,
                args.x11,
                args.reopen,
                args.dedicated,
                args.stock_ubo,
                args.ubo,
            )
