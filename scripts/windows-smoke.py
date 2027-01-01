#!/usr/bin/env python3
"""Exercise both engines from a local Windows ZIP on a private Sway display under Wine."""

import argparse
import hashlib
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
        raise RuntimeError(f"The Windows test missed a uBlock Origin check. {missing}")


def extract(archive, folder, compositor=False, ubo=False):
    """Extract the packaged helpers and return the folder of its one Chromium."""
    # The input must be our own build. Only run the packaged helpers.
    with ZipFile(archive) as source:
        packaging = runpy.run_path(str(ROOT / "scripts/windows-zip.py"))
        desktop = next(
            source.read(name) for name in ("mellow-desktop.exe", "Mellow-Next.exe")
            if name in source.namelist()
        )
        packaging["UBO"]["verify_archive"](
            source, desktop, packaging["RUNTIME"], packaging["WEB"]
        )
        chromium = "cef-ubo" if packaging["UBO"]["enabled"](desktop) else "cef"
        if ubo and chromium != "cef-ubo":
            raise ValueError("The Windows ZIP has no uBlock Origin for Chromium.")
        prefixes = (chromium + "/",) if compositor else (chromium + "/", "gecko/")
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
    for helper in (chromium + "/mellowcef.exe", "gecko/firefox.exe"):
        if not (folder / helper).is_file():
            raise ValueError(f"The Windows ZIP is missing {helper}.")
    return chromium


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
    stock_profile=None,
    lane=None,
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
            chromium = (lane.template / "chromium").read_text()
        else:
            sp.run(["wineboot", "--init"], env=env, check=True, timeout=100)
            sp.run(["wineserver", "-w"], env=env, check=True, timeout=60)
            chromium = extract(archive, folder, compositor, ubo)
            if lane and lane.prepare:
                (directory / "chromium").write_text(chromium)
                return
        # Most general tests open a page as Preview does, with the extension
        # off. Those about profiles and files open one as a tab does.
        env["MELLOW_CEF_OSR"] = rf"C:\Mellow\{chromium}\mellowcef.exe"
        skipped = ["https_document", "graphics::browser_animation"]
        shutil.copyfile(executable, folder / "test.exe")
        filters = [pattern]
        if stock_ubo or chromium == "cef-ubo":
            env["MELLOW_CEF_UBO"] = r"C:\Mellow\cef-ubo\mellowcef.exe"
        if stock_ubo:
            stage_blocker_test(folder, *stock_ubo)
            filters = [
                "chromium_stock::unavailable_extension_stops_both_launch_paths",
                "chromium_ubo::modified_extension_cannot_load_a_tab",
                "chromium_ubo::a_helper_of_its_own_refuses_the_profile_that_tabs_use",
            ]
        elif ubo:
            # A second install location exercises saved rules after an upgrade.
            shutil.copytree(folder / "cef-ubo", folder / "update")
            env["MELLOW_CEF_REPLACEMENT"] = r"C:\Mellow\update\mellowcef.exe"
            filters = ["chromium_ubo::" + name for name in (
                "cold_start", "comparison_blocks_on_first_load",
                "a_saved_profile_never_opens_without_the_extension",
                "a_private_comparison_runs_without_the_extension",
                "preview_uses_the_built_in_blocker",
                "ordinary_isolated_and_protected_profiles",
                "protected_downloads_stay_blocked", "protected_file_choices_stay_blocked",
                "a_linked_pane_shares_the_extension_profile_of_its_space",
                "a_helper_of_its_own_refuses_the_profile_that_tabs_use",
                "modified_extension_cannot_load_a_tab", "partition", "saved_profile",
                "stalled_restart_preserves_saved_data", "navigation_under_the_dashboard",
                "logger", "picker", "picker_rules_stay_in_one_partition", "typed_rule",
                "saved_filter", "saved_filter_after_update", "chromium_filter_list",
                "chromium_dynamic_rule",
                "only_a_page_that_opened_settles_the_profile_of_a_space",
                "only_a_comparison_gets_answers_about_its_page",
                "pages_that_must_stay_in_memory_leave_no_site_data_on_disk",
                "a_crash_leaves_temporary_site_data_only_until_the_next_launch",
                "a_protected_space_with_a_stuck_profile_falls_back_to_memory",
            )]
            if stock_profile:
                # Its stock helper writes the profile the new one has to open.
                with ZipFile(stock_profile) as source:
                    for name in source.namelist():
                        if name.startswith("cef/") and ".." not in name.split("/"):
                            source.extract(name, folder / "stock")
                env["MELLOW_CEF_OSR"] = r"C:\Mellow\stock\cef\mellowcef.exe"
                filters = ["chromium_ubo::a_stock_profile_keeps_its_sign_ins_and_gains_ublock"]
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
                    *(["--exact"] if stock_ubo or ubo or exact else []),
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
            check_results(tests, filters if stock_ubo or ubo or exact else [])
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
        "--ubo", action="store_true", help="Test uBlock Origin in Chromium from the Windows ZIP."
    )
    tests.add_argument(
        "--stock-ubo", type=Path, nargs=2, metavar=("DLL", "UBO_ZIP"),
        help="Check that the patched runtime’s DLL refuses stock CEF before loading a page.",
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
    parser.add_argument(
        "--stock-profile",
        type=Path,
        help="With --ubo, open a profile saved by stock Chromium from a development ZIP of this checkout.",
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
    for option in ("prepare", "template", "report"):
        parser.add_argument("--" + option, type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--exact", nargs="+", help=argparse.SUPPRESS)
    parser.add_argument("--list-tests", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.repeat < 1 or ((args.repeat > 1 or args.wheel_lines) and not args.filter):
        parser.error("Use a positive repeat count and select a test with --filter.")
    if args.stock_profile and not args.ubo:
        parser.error("Use --stock-profile with --ubo.")
    starts = args.gecko_starts if args.gecko_starts is not None else args.starts
    pattern = args.filter
    if starts is not None:
        if not 1 <= starts <= 1000 or args.gecko_compositor:
            parser.error("Choose 1 to 1,000 launches with the packaged helpers.")
        pattern = "gecko_starts" if args.gecko_starts is not None else "chromium_starts"
    elif args.reopen or args.dedicated:
        parser.error("Use --reopen or --dedicated with --starts or --gecko-starts.")
    binary = args.binary or test_binary(
        "startup" if starts is not None else "color_scheme" if args.color_scheme else "web",
        extension=bool(args.stock_ubo or args.ubo)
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
        root = (args.prepare or Path(work)).resolve()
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
                args.stock_profile,
                args,
            )
