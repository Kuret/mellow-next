#!/usr/bin/env python3
"""Compare how Gecko and Chromium scroll, answer input and open pages.

Each engine runs on a private Sway display in its own systemd scope, so the
CPU figures cover every process it starts. With --windows the engines come
from an extracted Windows build and run under Wine."""

import argparse
import json
import os
import subprocess as sp
import sys
import tempfile
from pathlib import Path

from wayland_test import ROOT, headless_display

WINDOWS = "x86_64-pc-windows-gnullvm"
TOOLS = {
    "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER": "x86_64-w64-mingw32-clang",
    "CC_x86_64_pc_windows_gnullvm": "x86_64-w64-mingw32-clang",
    "AR_x86_64_pc_windows_gnullvm": "llvm-ar",
}


def binary(windows):
    result = sp.check_output(
        [
            *("cargo", "test", "--release", "--locked", "--no-run"),
            *("-p", "mellow-host", "--test", "web", "--message-format=json"),
            *(["--target", WINDOWS] if windows else []),
        ],
        cwd=ROOT,
        env={**os.environ, **(TOOLS if windows else {})},
    )
    (exe,) = [
        event["executable"]
        for event in map(json.loads, result.splitlines())
        if event["reason"] == "compiler-artifact"
        and event["target"]["name"] == "web"
        and event.get("executable")
    ]
    return exe


def wine(folder, home):
    """A fresh prefix. Never touch the user's own Wine or Proton files."""
    prefix = home / "wine"
    env = {
        "WINEPREFIX": str(prefix),
        "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "mscoree,mshtml=",
        "HOME": str(home),
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "MELLOW_CEF_OSR": r"C:\Mellow\cef\mellowcef.exe",
        "MELLOW_GECKO": r"C:\Mellow\gecko\firefox.exe",
    }
    os.environ.update(env)
    sp.run(["wineboot", "--init"], check=True, timeout=100, stderr=sp.DEVNULL)
    sp.run(["wineserver", "-w"], check=True, timeout=60)
    target = prefix / "drive_c/Mellow"
    sp.run(["cp", "-aL", "--reflink=auto", folder, target], check=True)


def measure(engine, exe, windows):
    with tempfile.TemporaryDirectory(prefix="mellow-pace-") as work:
        home = Path(work).resolve()
        with headless_display(home, 1280, 800):
            if windows:
                wine(windows, home)
            group = Path("/proc/self/cgroup").read_text().rpartition(":")[2].strip()
            counter = f"/sys/fs/cgroup{group}/cpu.stat"
            if windows:
                counter = "Z:" + counter.replace("/", "\\")
            test = sp.run(
                [
                    *(["wine"] if windows else []),
                    *(exe, f"pace::{engine}_pace", "--exact", "--ignored", "--nocapture"),
                ],
                env={**os.environ, "MELLOW_PACE_CPU": counter},
                stdout=sp.PIPE,
                stderr=sp.STDOUT,
                text=True,
                timeout=300,
            )
            if windows:
                sp.run(["wineserver", "-k"], check=False, timeout=20)
    lines = [x[5:] for x in test.stdout.splitlines() if x.startswith("PACE ")]
    print("\n".join(lines), flush=True)
    if test.returncode:
        print(test.stdout[-3000:], file=sys.stderr)
    return test.returncode


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engines", nargs="*", default=["chromium", "gecko"])
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument(
        "--windows", type=Path, help="a folder with the cef and gecko helpers for Windows"
    )
    parser.add_argument("--inside", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        raise SystemExit(measure(args.engines[0], args.inside, args.windows))
    exe = binary(args.windows)
    scope = ["systemd-run", "--user", "--scope", "--quiet", sys.executable, __file__]
    if args.windows:
        scope += ["--windows", args.windows.resolve()]
    failed = 0
    for _ in range(args.repeat):
        for engine in args.engines:
            failed |= sp.run([*scope, "--inside", exe, engine]).returncode
    raise SystemExit(failed)
