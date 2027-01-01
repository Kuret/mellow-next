#!/usr/bin/env python3
"""Compare how Gecko and Chromium scroll, answer input and open pages.

Each engine runs on a private Sway display in its own systemd scope, so the
CPU figures cover every process it starts. With --windows the engines come
from an extracted Windows build and run under Wine."""

import argparse
import json
import os
import runpy
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

from wayland_test import ROOT, headless_display
from release_jobs import disk

WINDOWS = "x86_64-pc-windows-gnullvm"
TOOLS = {
    "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER": "x86_64-w64-mingw32-clang",
    "CC_x86_64_pc_windows_gnullvm": "x86_64-w64-mingw32-clang",
    "AR_x86_64_pc_windows_gnullvm": "llvm-ar",
}


def binary(windows, linked=False):
    result = sp.check_output(
        [
            *("cargo", "test", "--release", "--locked", "--no-run"),
            *("-p", "mellow-host", "--test", "web", "--message-format=json"),
            *(["--target", WINDOWS] if windows else []),
            *(["--features", "windows-ladybird"] if linked else []),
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
    ubo = (folder / "cef-ubo").is_dir()
    chromium = "cef-ubo" if ubo else "cef"
    env = {
        "WINEPREFIX": str(prefix),
        "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "mscoree,mshtml=",
        "HOME": str(home),
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "MELLOW_CEF_UBO" if ubo else "MELLOW_CEF_OSR": (
            rf"C:\Mellow\{chromium}\mellowcef.exe"
        ),
        "MELLOW_GECKO": r"C:\Mellow\gecko\firefox.exe",
    }
    os.environ.pop("MELLOW_CEF_UBO", None)
    os.environ.update(env)
    sp.run(["wineboot", "--init"], check=True, timeout=100, stderr=sp.DEVNULL)
    sp.run(["wineserver", "-w"], check=True, timeout=60)
    target = prefix / "drive_c/Mellow"
    sp.run(["cp", "-aL", "--reflink=auto", folder, target], check=True)


def processors():
    line = Path("/proc/stat").read_text().splitlines()[0].split()[1:9]
    times = [int(value) for value in line]
    return sum(times), times[3] + times[4]


def load(before):
    """The share of all processors in use since an earlier reading."""
    total, idle = (b - a for a, b in zip(before, processors()))
    return 1 - idle / max(total, 1)


def settle(limit):
    # Another build on this machine can halve every frame rate, even for a
    # process that gets priority. The figure below says how busy it was.
    until = time.monotonic() + limit
    quiet = 0
    while quiet < 3 and time.monotonic() < until:
        before = processors()
        time.sleep(1)
        quiet = quiet + 1 if load(before) < 0.25 else 0


def measure(engine, exe, windows):
    settle(int(os.environ.get("MELLOW_PACE_WAIT", "45")))
    with tempfile.TemporaryDirectory(dir=disk(), prefix="mp-") as work:
        home = Path(work).resolve()
        with headless_display(home, 1280, 800):
            if windows:
                if windows.is_file():
                    folder = home / "kit"
                    runpy.run_path(ROOT / "scripts/windows-smoke.py")["extract"](windows, folder)
                    windows = folder
                wine(windows, home)
            group = Path("/proc/self/cgroup").read_text().rpartition(":")[2].strip()
            counter = f"/sys/fs/cgroup{group}/cpu.stat"
            if windows:
                counter = "Z:" + counter.replace("/", "\\")
            before = processors()
            test = sp.run(
                [
                    *(["wine"] if windows else []),
                    *(exe, f"pace::{engine}_{os.environ.get('MELLOW_PACE_TEST', 'pace')}", "--exact", "--ignored", "--nocapture"),
                ],
                env={**os.environ, "MELLOW_PACE_CPU": counter},
                stdout=sp.PIPE,
                stderr=sp.STDOUT,
                text=True,
                timeout=300,
            )
            busy = load(before)
            if windows:
                sp.run(["wineserver", "-k"], check=False, timeout=20)
    lines = [x[5:] for x in test.stdout.splitlines() if x.startswith("PACE ")]
    print("\n".join(lines))
    print(f"all processors     {busy:6.1%} busy", flush=True)
    if test.returncode or not lines:
        print(test.stdout[-3000:], file=sys.stderr)
    return test.returncode or int(not lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engines", nargs="*", default=["chromium", "gecko"])
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument(
        "--windows", type=Path, help="a Windows ZIP or its extracted folder"
    )
    parser.add_argument(
        "--only", help="run only these parts, such as open,switch,scroll,answer"
    )
    parser.add_argument(
        "--idle",
        type=int,
        metavar="TABS",
        help="measure an idle browser with this many tabs for two minutes instead",
    )
    parser.add_argument(
        "--caret", action="store_true", help="with --idle, leave a caret in a text field"
    )
    parser.add_argument(
        "--linked",
        action="store_true",
        help="measure every pane of a comparison instead, with each of these engines "
        "leading. Ladybird takes part if MELLOW_LADYBIRD_BROWSER is set. "
        "--only takes text,images,list",
    )
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--inside", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        raise SystemExit(measure(args.engines[0], args.inside, args.windows))
    if args.idle:
        os.environ.update(
            MELLOW_PACE_TEST="idle_cost",
            MELLOW_PACE_TABS=str(args.idle),
            MELLOW_PACE_CARET=str(int(args.caret)),
        )
    if args.linked:
        os.environ["MELLOW_PACE_TEST"] = "linked"
    if args.only:
        os.environ["MELLOW_PACE_ONLY"] = args.only
    exe = args.binary or binary(args.windows, args.linked)
    scope = ["systemd-run", "--user", "--scope", "--quiet"]
    scope += ["-p", "CPUWeight=10000"]
    if args.binary:
        # The release runner already measures the job in a private scope.
        scope = []
    scope += [sys.executable, __file__]
    if args.windows:
        scope += ["--windows", args.windows.resolve()]
    failed = 0
    for _ in range(args.repeat):
        for engine in args.engines:
            failed |= sp.run([*scope, "--inside", exe, engine]).returncode
    raise SystemExit(failed)
