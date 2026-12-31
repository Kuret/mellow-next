#!/usr/bin/env python3
"""Run the local checks that a finished Mac build supports, then summarize them.

Each check is a flag of the app's own mellow-desktop binary, which serves its
own loopback pages and creates its own temporary profiles. A flag that a build
lacks would reach the ordinary browser's argument parser, so this script passes
only the flags that the bundle shows to be compiled in.
"""

import argparse
import math
import os
import platform
import plistlib
import shutil
import signal
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path
from xml.parsers.expat import ExpatError

BINARY = "Contents/MacOS/mellow-desktop"
# The same places where the app looks for its engines.
HELPERS = {
    "Chromium": "Contents/Helpers/mellowcef.app/Contents/MacOS/mellowcef",
    "Gecko": "Contents/Helpers/Mellow Gecko.app/Contents/MacOS/firefox",
}
COMPARISON = "--check-webkit-comparison"
# The guide prints this line after each engine's turn as the leader.
LED = "{} led all {} panes through a hover, a click and scrolling in both directions."
TABS = "WebKit tabs aren’t enabled in this build"


def parts(app):
    """Read the variant from the bundle. The binary has no way to report it."""
    with open(app / "Contents/Info.plist", "rb") as source:
        manifest = plistlib.load(source)
    if not isinstance(manifest, dict) or manifest.get("CFBundleExecutable") != Path(BINARY).name:
        return None
    found = {name: (app / path).is_file() for name, path in HELPERS.items()}
    # macos-app.sh keeps the loopback exceptions only in a WebKit build.
    found["WebKit"] = "NSAppTransportSecurity" in manifest
    return found, manifest.get("MellowWebKitTabs") is True


def plan(found, tabs):
    """Pair each check with its arguments and time limit, or a reason to skip it."""
    rows = []

    def add(name, args, limit, *needs, skip=""):
        missing = [part for part in needs if not found[part]]
        if missing:
            skip = "this build doesn’t include " + " or ".join(missing)
        rows.append((name, args, limit, skip))

    if found["Chromium"] and found["Gecko"]:
        add("Engine checks with renderer restrictions", ["--check-renderers"], 900)
    else:
        add("Engine checks", ["--check-engines"], 600)
        # The stricter check fails by design unless both engines report.
        add("Renderer restrictions", ["--check-renderers"], 900, "Chromium", "Gecko")
    skip = "" if tabs else TABS
    add("WebKit tabs", ["--check-webkit-tabs"], 300, "WebKit", skip=skip)
    add("WebKit site data", ["--check-webkit-sites"], 600, "WebKit")
    for peer, order in [("Chromium", "Chromium,WebKit"), ("Gecko", "WebKit,Gecko")]:
        add(
            f"WebKit comparison with {peer}",
            [COMPARISON, order, "100"],
            300,
            "WebKit",
            peer,
        )
    if found["Chromium"] and found["WebKit"] and found["Gecko"]:
        add(
            "Three-engine comparison",
            [COMPARISON, "Chromium,WebKit,Gecko", "100"],
            300,
        )
    return rows


def run(binary, args, limit):
    """Return a problem and the output. No problem means that the check passed."""
    scratch = Path(tempfile.mkdtemp(prefix="mellow-check-"))
    try:
        home = scratch / "home"
        home.mkdir()
        (scratch / "tmp").mkdir()
        # An override could aim a check at another engine or at saved data.
        env = {k: v for k, v in os.environ.items() if not k.startswith("MELLOW_")}
        # Foundation resolves the home directory independently of HOME.
        # Keep test stores in this check's folder, including across restart.
        env.update(HOME=str(home), CFFIXED_USER_HOME=str(home), TMPDIR=str(scratch / "tmp"))
        # A pipe would stay open for as long as any helper outlives the check.
        with open(scratch / "output", "wb") as output:
            try:
                child = sp.Popen(
                    [str(binary), *args],
                    stdin=sp.DEVNULL,
                    stdout=output,
                    stderr=sp.STDOUT,
                    cwd=home,
                    env=env,
                    start_new_session=True,
                )
            except OSError as error:
                return f"couldn’t start ({error.strerror})", ""
        try:
            code = child.wait(limit)
            if code < 0:
                problem = f"stopped by signal {-code}"
            else:
                problem = f"exit status {code}" if code else ""
        except sp.TimeoutExpired:
            problem = f"timed out after {limit:g} s"
        finally:
            # Engine helpers share the group. Leave none behind with the test
            # data. macOS reports a group of finished processes as an error.
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except OSError:
                pass
            child.wait()
        report = (scratch / "output").read_text(errors="replace").strip()
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    if scratch.exists():
        problem = problem or f"couldn’t remove the test data in {scratch}"
    return problem, report


def finished(args, report):
    """A comparison must show that every engine led. Exit status 0 isn't enough."""
    if args[0] != COMPARISON:
        return True
    engines = args[1].split(",")
    lines = report.splitlines()
    return all(LED.format(engine, len(engines)) in lines for engine in engines)


def check(app, found, tabs=False, limit=None):
    binary = app / BINARY
    problem, label = run(binary, ["--version"], 30)
    if problem or not label.startswith("Mellow Next "):
        if label:
            print(label)
        print(f"Couldn’t read the Mellow Next version from {binary}. No checks ran.")
        return 1
    included = [name for name, present in found.items() if present]
    print(f"{label} · {platform.platform()}")
    print("This build includes " + (", ".join(included) or "no engines") + ".")
    checks = plan(found, tabs)
    if any(args[0] == COMPARISON and not skip for _, args, _, skip in checks):
        print("Keep the Mac unlocked and the comparison window in front.")
    results = []
    for name, args, default, skip in checks:
        if skip:
            results.append(("SKIP", name, skip))
            continue
        print(f"\n--- {name} ---", flush=True)
        start = time.monotonic()
        problem, report = run(binary, args, limit or default)
        seconds = f"{time.monotonic() - start:.0f} s"
        print(report or "No output.")
        if not problem and not finished(args, report):
            problem = "the guide check ended early"
        if problem:
            results.append(("FAIL", name, f"{problem} ({seconds})"))
        else:
            results.append(("PASS", name, seconds))
    print("\n--- Summary ---")
    for state, name, detail in results:
        print(f"{state}  {name}: {detail}")
    states = [state for state, _, _ in results]
    count = states.count
    print(f"{count('PASS')} passed, {count('FAIL')} failed, {count('SKIP')} skipped")
    return 1 if "FAIL" in states else 0


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Run the local checks supported by a Mellow Next.app built with "
        "scripts/macos-app.sh. "
        "The checks use local pages and temporary browser data. "
        "They use no relay and leave your saved Spaces alone.",
        epilog="The exit status is 0 only if every check that ran passed.",
    )
    parser.add_argument(
        "app",
        type=Path,
        help="path to the Mellow Next.app printed by the builder",
    )
    parser.add_argument(
        "--webkit-tabs",
        action="store_true",
        help="check WebKit tabs in older builds made with MELLOW_WITH_WEBKIT_TABS=1",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        metavar="SECONDS",
        help="stop each check after this many seconds instead of its own time limit",
    )
    options = parser.parse_args(argv)
    if platform.system() != "Darwin":
        parser.error("Run this command on a Mac.")
    if options.timeout is not None and (not math.isfinite(options.timeout) or options.timeout <= 0):
        parser.error("Choose a timeout above zero.")
    app = options.app.resolve()
    try:
        variant = parts(app)
    except (OSError, ValueError, ExpatError):
        variant = None
    if variant is None or not (app / BINARY).is_file() or not os.access(app / BINARY, os.X_OK):
        parser.error(f"{options.app} isn’t a Mellow Next.app.")
    found, tabs = variant
    if options.webkit_tabs and not found["WebKit"]:
        parser.error("--webkit-tabs needs WebKit. This build doesn’t include WebKit.")
    try:
        return check(app, found, tabs or options.webkit_tabs, options.timeout)
    except KeyboardInterrupt:
        print("\nStopped before the checks finished.")
        return 130


if __name__ == "__main__":
    sys.stdout.reconfigure(errors="replace")
    sys.exit(main())
