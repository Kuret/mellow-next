#!/usr/bin/env python3
"""Check saved Linux engine choices in the extracted launcher with disposable site data."""

import argparse
import os
import runpy
import shutil
import tempfile
import time
from pathlib import Path

from wayland_test import (
    BIN,
    ROOT,
    checked,
    default_engine,
    headless_display,
    key,
    renderer_children,
    test_directory_prefix,
    wait_for,
)

lab = runpy.run_path(ROOT / "scripts/browser-smoke.py")


def run(root, desktop):
    # Only the small client is copied. The helpers stay in the extracted kit.
    bundle = root / "kit"
    bundle.mkdir()
    shutil.copy2(desktop, bundle / "mellow-desktop")
    shutil.copy2(BIN / "Mellow-Next", bundle)
    for name in ("cef", "cef-ubo", "webkit", "gecko"):
        (bundle / name).symlink_to((BIN / name).resolve(strict=True))

    home = root / "browser"
    record = home / "linux-engines"
    stock = (bundle / "cef/mellowcef").resolve(strict=True)
    ubo = (bundle / "cef-ubo/mellowcef").resolve(strict=True)
    webkit = (bundle / "webkit/mellow-webkit").resolve(strict=True)
    assert stock != ubo

    def choose(row):
        steps = ["-k", "Down", "-s", "90"] * row
        checked("wtype", "-s", "130", *steps, "-k", "Return", "-s", "140")

    def change(row, enabled, expected):
        key("t", value="> optional engines")
        choose(row)
        choose(0 if enabled else 1)
        wait_for(lambda: record.exists() and record.read_text().strip() == expected)
        checked("wtype", "-k", "Escape", "-s", "130")

    def launched(process, path):
        return bool(renderer_children(process, path))

    def stop(process):
        key("q")
        assert process.wait(timeout=15) == 0

    with (
        lab["site"]() as (base, _, requests),
        lab["site"](webkit=True) as (wk, _, wk_requests),
        headless_display(root, lab["WIDTH"], keyring=True) as start,
    ):
        env = os.environ.copy()
        for var in ("MELLOW_CEF_UBO", "MELLOW_WEBKIT", "MELLOW_GECKO"):
            env.pop(var, None)

        def open_browser(name, *flags):
            start("keyboard-" + name, "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            peer = start(name, bundle / "Mellow-Next", *flags, "--data", home, env=env)
            window = lab["Window"](peer)
            window.focus()
            time.sleep(0.35)
            return peer, window

        process, window = open_browser("stock")
        assert not record.exists()
        key("t", value=base + "/field-check?save")
        window.pixel(lab["BLUE"])
        assert launched(process, stock)
        change(0, True, "chromium-ubo")
        change(1, True, "webkit chromium-ubo")
        key("t", value=base + "/field-check")
        window.pixel(lab["GREEN"])
        assert launched(process, stock) and not launched(process, ubo)
        stop(process)
        print("Saving both choices kept the running Chromium session intact.")

        process, window = open_browser("both")
        key("t", value=base + "/field-check")
        window.pixel(lab["PLUM"])
        assert launched(process, ubo) and not launched(process, stock)
        key("t", value="> logger")
        wait_for(lambda: window.logger_toolbar(245), 15)
        checked("wtype", "-k", "Escape")
        window.pixel(lab["PLUM"])
        default_engine(False, webkit=True)
        key("t", value=wk + "/entry")
        window.pixel(lab["BLUE"])
        assert launched(process, webkit) and wk_requests["/entry"] == 1
        default_engine(False)
        stop(process)
        print("The next launch opened the uBlock Origin logger and a WebKit page.")

        # A partial upgrade must not expose the standard helper's cookies.
        (bundle / "cef-ubo").unlink()
        before = requests.copy()
        process, window = open_browser("missing")
        key("t", value=base + "/article")
        window.title("127.0.0.1:" + base.rsplit(":", 1)[1] + " · Mellow Next")
        change(0, False, "webkit")
        change(1, False, "default")
        assert not launched(process, stock) and not launched(process, ubo)
        assert requests == before
        stop(process)
        (bundle / "cef-ubo").symlink_to((BIN / "cef-ubo").resolve(strict=True))
        print("Removing the uBlock Origin helper blocked the request.")

        process, window = open_browser("override", "--webkit", "--chromium-ubo")
        key("t", value=base + "/field-check")
        window.pixel(lab["PLUM"])
        assert launched(process, ubo)
        default_engine(False, webkit=True)
        key("t", value=wk + "/entry")
        # The entry page turns red when local storage survived the restart.
        window.pixel("ff0000")
        assert launched(process, webkit) and wk_requests["/entry"] == 2
        default_engine(False)
        assert record.read_text() == "default\n"
        stop(process)

        process, window = open_browser("restored")
        key("t", value=base + "/field-check")
        window.pixel(lab["GREEN"])
        assert launched(process, stock) and not launched(process, ubo)
        stop(process)
        print("The launch flags left the saved choices and the original Chromium sign-in intact.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, default=BIN / "mellow-desktop")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-engines-")) as temp:
        run(Path(temp).resolve(), args.desktop)
