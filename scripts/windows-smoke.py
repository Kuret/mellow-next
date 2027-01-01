#!/usr/bin/env python3
"""Exercise both engines from a local Windows ZIP on a private Sway display under Wine."""

import argparse
import json
import os
import re
import runpy
import shutil
import signal
import subprocess as sp
import sys
import tempfile
import threading
import time
from pathlib import Path, PureWindowsPath
from zipfile import ZipFile

from wayland_test import ROOT, headless_display
from release_jobs import STOP, disk
import wine_lanes


def test_binary(suite="web"):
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


def run_tests(command, *, timeout, report=None, **options):
    """Show the results as they come in, and keep them."""
    end = time.monotonic() + timeout
    with sp.Popen(command, stdout=sp.PIPE, **options) as tests:
        timer = threading.Timer(timeout, tests.kill)
        timer.start()
        try:
            lines = []
            results = {}
            previous = time.monotonic()
            for line in tests.stdout:
                lines.append(line)
                if report:
                    previous = wine_lanes.record(line, previous, results)
                sys.stdout.buffer.write(line)
                sys.stdout.buffer.flush()
        finally:
            timer.cancel()
            if report:
                report.write_text(json.dumps(results, indent=2))
    if time.monotonic() >= end:
        raise sp.TimeoutExpired(command, timeout)
    return sp.CompletedProcess(command, tests.returncode, b"".join(lines))


def check_results(tests, names):
    """A filter that matches nothing also succeeds. Require what we asked for."""
    tests.check_returncode()
    passed = re.search(rb"^test result: ok\. (\d+) passed", tests.stdout, re.M)
    passed = int(passed[1]) if passed else 0
    if not passed:
        raise RuntimeError("No Windows test matched.")
    # These run with --exact, so each name stands for one test.
    missing = [name for name in names if f"test {name} ...".encode() not in tests.stdout]
    if missing or names and passed != len(names):
        raise RuntimeError(f"The Windows run missed a test. {missing}")


def extract(archive, folder, compositor=False):
    # The input must be our own build. Only run the packaged helpers.
    with ZipFile(archive) as source:
        packaging = runpy.run_path(str(ROOT / "scripts/windows-zip.py"))
        desktop = next(
            source.read(name) for name in ("mellow-desktop.exe", "Mellow-Next.exe")
            if name in source.namelist()
        )
        packaging["verify_chromium"](source, desktop)
        prefixes = ("cef/", "blocking/") if compositor else ("cef/", "blocking/", "gecko/")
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
    lane=None,
):
    home = directory / "home"
    home.mkdir(mode=0o700, exist_ok=x11 or bool(lane and lane.warm))
    prefix = directory / "wine"
    env = {
        "HOME": str(home),
        "XDG_RUNTIME_DIR": str(directory),
        "LANG": "C.UTF-8",
        "PATH": os.environ["PATH"],
        "TMPDIR": str(directory),
        "WINEPREFIX": str(prefix),
        # A crash in the warm-up must leave its exception in the log.
        "WINEDEBUG": "fixme-all,err+all" if lane and lane.warm else "-all",
        "WINEDLLOVERRIDES": "mscoree,mshtml=",
        "LIBGL_ALWAYS_SOFTWARE": "1",
        "MELLOW_TEST_NATIVE_INSPECTOR": "1",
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
        folder = prefix / "drive_c/Mellow"
        if lane and lane.template:
            wine_lanes.clone(lane.template, directory)
        elif not (lane and lane.warm):
            sp.run(["wineboot", "--init"], env=env, check=True, timeout=100)
            sp.run(["wineserver", "-w"], env=env, check=True, timeout=60)
            extract(archive, folder, compositor)
            if lane and lane.prepare:
                return
        env["MELLOW_CEF_OSR"] = r"C:\Mellow\cef\mellowcef.exe"
        skipped = ["https_document", "graphics::browser_animation"]
        shutil.copyfile(executable, folder / "test.exe")
        filters = [pattern]
        if lane and lane.list_tests:
            sp.run(["wine", r"C:\Mellow\test.exe", "--list", "--ignored",
                    *(part for name in skipped for part in ("--skip", name))],
                   cwd=folder, env=env, timeout=90, check=True)
            return
        exact = lane and lane.exact
        if exact:
            filters = exact
        if lane and lane.wheel_lines:
            sp.run(["wine", "reg", "add", r"HKCU\Control Panel\Desktop", "/v",
                    "WheelScrollLines", "/d", str(lane.wheel_lines), "/f"],
                   env=env, check=True, timeout=60)
            sp.run(["wineserver", "-w"], env=env, timeout=60, check=True)
        for _ in range(lane.repeat if lane else 1):
            tests = run_tests(
                [
                    "wine",
                    r"C:\Mellow\test.exe",
                    *filters,
                    *(["--exact"] if exact else []),
                    "--ignored",
                    *([] if exact else ["--nocapture"]),
                    "--test-threads=1",
                    *(part for name in skipped for part in ("--skip", name)),
                ],
                cwd=folder,
                env=env,
                report=lane.report if lane else None,
                # 158 of the 172 general tests took 24 minutes on a busy host.
                timeout=2400 if starts is None else 60 + starts * 45,
            )
            check_results(tests, filters if exact else [])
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
    tests.add_argument("--lanes", type=int, choices=[1, 2, 3])
    parser.add_argument("--wheel-lines", type=int, choices=[1, 3, 6])
    parser.add_argument("--repeat", type=int, default=1)
    parser.add_argument("--state", type=Path, default=disk() / f"mellow-wine-{os.getuid()}")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--binary", type=Path)
    for option in ("prepare", "warm", "template", "report"):
        parser.add_argument("--" + option, type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--exact", nargs="+", help=argparse.SUPPRESS)
    parser.add_argument("--list-tests", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.repeat < 1 or ((args.repeat > 1 or args.wheel_lines) and not args.filter):
        parser.error("Use a positive repeat count and select a test with --filter.")
    starts = args.gecko_starts if args.gecko_starts is not None else args.starts
    pattern = args.filter
    if starts is not None:
        if not 1 <= starts <= 1000 or args.gecko_compositor:
            parser.error("Choose 1 to 1,000 launches with the packaged helpers.")
        pattern = "gecko_starts" if args.gecko_starts is not None else "chromium_starts"
    elif args.reopen or args.dedicated:
        parser.error("Use --reopen or --dedicated with --starts or --gecko-starts.")
    binary = args.binary or test_binary(
        "startup" if starts is not None else "color_scheme" if args.color_scheme else "web"
    )
    if args.lanes:
        signal.signal(signal.SIGTERM, lambda *_: STOP.set())
        args.state.mkdir(parents=True, exist_ok=True, mode=0o700)
        disk(args.state)
        if args.x11 or args.gecko_compositor:
            parser.error("Use --lanes with the packaged Wayland tests.")
        spec = json.loads((ROOT / "scripts/release_suites.json").read_text())["suites"]["windows-general"]
        output = args.output or Path(tempfile.mkdtemp(dir=disk(), prefix="mellow-results-"))
        raise SystemExit(wine_lanes.run(args.archive, binary, args.lanes, output, args.state, spec))
    with tempfile.TemporaryDirectory(dir=disk(), prefix="mw-") as work:
        root = (args.prepare or args.warm or Path(work)).resolve()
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
                args,
            )
