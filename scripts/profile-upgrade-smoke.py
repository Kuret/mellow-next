#!/usr/bin/env python3
"""Open Chromium profiles of an earlier Linux package in the one in MELLOW_BIN.

Sign-ins and other site data have to stay, without a renamed folder, and
uBlock Origin from an earlier package must not start. The earlier package stays
in place, as it does when somebody extracts an update next to it.

Out of scope: a profile that the unpublished build b701bbdd started and that a
published build opened afterwards. The published build drops its local storage
and IndexedDB, so a loss there is not a regression. See docs/UPDATES.md.
"""

import argparse
import os
import runpy
import tempfile
import time
from pathlib import Path

from wayland_test import (
    BIN,
    ROOT,
    continue_upgrade,
    headless_display,
    key,
    renderer_children,
    test_directory_prefix,
)

lab = runpy.run_path(ROOT / "scripts/browser-smoke.py")
SAVE, READ = "/field-check?save", "/field-check"
# The page is blue when it stores a cookie, green when it finds one and plum
# without one.
NEW, KNOWN, UNKNOWN = "BLUE", "GREEN", "PLUM"
UBLOCK = "--chromium-ubo"


def stores(home):
    """The Chromium folders of all Spaces and the recorded choices."""
    folders = sorted(
        path.relative_to(home).as_posix() for path in home.rglob("chromium*")
        if path.is_dir() and path.parent.parent.name == "sites"
    )
    return folders, [path.read_text() for path in sorted(home.rglob("chromium.choice"))]


def extension_data(home):
    """Every extension opens its storage when it starts, which changes the log."""
    return {
        path.relative_to(home).as_posix(): (path.stat().st_size, path.stat().st_mtime_ns)
        for path in home.rglob("Local Extension Settings/*/*")
        # Chromium's own PDF viewer and others keep nothing there.
        if path.is_file()
    }


def run(root, earlier):
    two = (earlier / "cef").is_dir() and (earlier / "cef-ubo").is_dir()
    count = 0
    with (
        lab["site"]() as (base, _, _),
        headless_display(root, lab["WIDTH"], keyring=True) as start,
    ):
        # With the private display, but without a helper from this shell.
        env = {k: v for k, v in os.environ.items() if not k.startswith("MELLOW_")}

        def visit(package, home, page, color, *flags, notice=False):
            """Open one page. Return the Chromium folders that the browser ran."""
            nonlocal count
            count += 1
            start(f"keyboard-{count}", "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            browser = start(f"browser-{count}", package / "Mellow-Next", *flags, "--data", home, env=env)
            window = lab["Window"](browser)
            window.focus()
            time.sleep(0.35)
            if notice:
                continue_upgrade(home)
            key("t", value=base + page)
            window.pixel(lab[color])
            ran = {
                name for name in ("cef", "cef-ubo")
                if (package / name).is_dir()
                and renderer_children(browser, (package / name / "mellowcef").resolve())
            }
            key("q")
            assert browser.wait(timeout=15) == 0
            return ran

        def upgrade(home, color=KNOWN):
            """Two starts of the new package on a folder of the earlier one."""
            folders, _ = stores(home)
            before = extension_data(home)
            notice = bool(before) or any(p.endswith("/chromium-ubo") for p in folders)
            assert visit(BIN, home, READ, color, notice=notice) == {"cef"}
            assert visit(BIN, home, READ, color) == {"cef"}
            after, choice = stores(home)
            # A Space can get the other folder. None is renamed or removed.
            assert set(folders) <= set(after), (folders, after)
            assert extension_data(home) == before, "An extension of the earlier package started."
            return len(before), after, choice

        def downgrade(home, *flags):
            """Somebody goes back to the earlier package, then updates again."""
            visit(earlier, home, READ, KNOWN, *flags)
            visit(BIN, home, READ, KNOWN)

        home = root / "one"
        ran = visit(earlier, home, SAVE, NEW)
        files, folders, _ = upgrade(home)
        downgrade(home)
        assert ran == {"cef"} or files, "The earlier package left no uBlock Origin settings."
        print(f"Signed in with {min(ran)}. The sign-in stayed in {folders}.")

        if two:
            home = root / "ublock"
            assert visit(earlier, home, SAVE, NEW, UBLOCK) == {"cef-ubo"}
            files, folders, _ = upgrade(home)
            downgrade(home, UBLOCK)
            assert files
            print(f"Signed in with uBlock Origin. The sign-in stayed in {folders}.")

            home = root / "ublock-last"
            visit(earlier, home, READ, UNKNOWN)
            visit(earlier, home, SAVE, NEW, UBLOCK)
            _, folders, choice = upgrade(home)
            print(f"Used both, uBlock Origin last. Its sign-in stayed. {folders} {choice}")

            home = root / "ublock-first"
            visit(earlier, home, READ, UNKNOWN, UBLOCK)
            visit(earlier, home, SAVE, NEW)
            _, folders, choice = upgrade(home)
            print(f"Used both, uBlock Origin first. The other sign-in stayed. {folders} {choice}")

            assert visit(earlier, home, READ, UNKNOWN, UBLOCK) == {"cef-ubo"}
            print("The earlier package still opens the folder that was left alone.")
    print("Every earlier profile kept its site data.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("earlier", type=Path, help="extracted Mellow-Next directory of the earlier package")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-profiles-")) as temp:
        run(Path(temp).resolve(), args.earlier.resolve(strict=True))
