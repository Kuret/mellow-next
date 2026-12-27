#!/usr/bin/env python3
"""Exercise both engines from a local Windows ZIP on a private Sway display under Wine."""

import argparse
import json
import os
import shutil
import subprocess as sp
import tempfile
from pathlib import Path, PureWindowsPath
from zipfile import ZipFile

from wayland_test import ROOT, headless_display


def test_binary():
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
            "web",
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
        and event["target"]["name"] == "web"
        and event.get("executable")
    ]
    return exe


def extract(archive, folder):
    # The input must be our own build. Only run the packaged helpers.
    with ZipFile(archive) as source:
        for entry in source.namelist():
            if not entry.startswith(("cef/", "gecko/")):
                continue
            path = PureWindowsPath(entry)
            if path.drive or ".." in path.parts or "\\" in entry or ":" in entry:
                raise ValueError(f"Unexpected Windows path {entry!r}.")
            source.extract(entry, folder)
    for helper in ("cef/mellowcef.exe", "gecko/firefox.exe"):
        if not (folder / helper).is_file():
            raise ValueError(f"The Windows ZIP is missing {helper}.")


def run(archive, executable, directory, pattern):
    home = directory / "home"
    home.mkdir(mode=0o700)
    prefix = directory / "wine"
    env = {
        "HOME": str(home),
        "XDG_RUNTIME_DIR": str(directory),
        "XDG_SESSION_TYPE": "wayland",
        "WAYLAND_DISPLAY": os.environ["WAYLAND_DISPLAY"],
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
        extract(archive, folder)
        shutil.copyfile(executable, folder / "test.exe")
        sp.run(
            [
                "wine",
                r"C:\Mellow\test.exe",
                pattern,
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
            check=True,
            timeout=420,
        )
    finally:
        if prefix.is_dir():
            sp.run(["wineserver", "-k"], env=env, timeout=10, check=False)
            sp.run(["wineserver", "-w"], env=env, timeout=15, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--filter", default="", help="match part of a Rust test name")
    args = parser.parse_args()
    binary = test_binary()
    with tempfile.TemporaryDirectory(prefix="mellow-windows-") as work:
        root = Path(work).resolve()
        with headless_display(root, 1280, 800):
            run(args.archive, binary, root, args.filter)
