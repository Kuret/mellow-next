#!/usr/bin/env python3
"""Check the packaged Chromium and saved engine choices in the extracted Linux launcher."""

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
    assert not (BIN / "cef").exists()
    has_webkit = (BIN / "webkit/mellow-webkit").is_file()
    for name in ("cef-ubo", "gecko", *(["webkit"] if has_webkit else [])):
        (bundle / name).symlink_to((BIN / name).resolve(strict=True))

    home = root / "browser"
    home.mkdir(mode=0o700)
    record = home / "linux-engines"
    # A build with two Chromium engines wrote this.
    record.write_text("chromium-ubo\n")
    record.chmod(0o600)
    chromium = (bundle / "cef-ubo/mellowcef").resolve(strict=True)

    def choose(row):
        steps = ["-k", "Down", "-s", "90"] * row
        checked("wtype", "-s", "130", *steps, "-k", "Return", "-s", "140")

    def set_webkit(enabled, expected):
        key("t", value="> optional engines")
        choose(0)
        choose(0 if enabled else 1)
        wait_for(lambda: record.read_text().strip() == expected)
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
        for var in ("MELLOW_CEF_UBO", "MELLOW_CEF_OSR", "MELLOW_WEBKIT", "MELLOW_GECKO"):
            env.pop(var, None)

        def open_browser(name, *flags):
            start("keyboard-" + name, "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            peer = start(name, bundle / "Mellow-Next", *flags, "--data", home, env=env)
            window = lab["Window"](peer)
            window.focus()
            time.sleep(0.35)
            return peer, window

        process, window = open_browser("first")
        key("t", value=base + "/field-check?save")
        window.pixel(lab["BLUE"])
        assert launched(process, chromium)
        key("t", value="> logger")
        wait_for(lambda: window.logger_toolbar(245), 15)
        checked("wtype", "-k", "Escape")
        window.pixel(lab["BLUE"])
        if has_webkit:
            set_webkit(True, "webkit chromium-ubo")
        stop(process)
        print("Chromium opened the uBlock Origin logger without any option.")

        process, window = open_browser("former-option", "--chromium-ubo")
        key("t", value=base + "/field-check")
        window.pixel(lab["GREEN"])
        assert launched(process, chromium)
        if has_webkit:
            default_engine(False, webkit=True)
            key("t", value=wk + "/entry")
            window.pixel(lab["BLUE"])
            assert wk_requests["/entry"] == 1
            assert launched(process, (bundle / "webkit/mellow-webkit").resolve(strict=True))
            default_engine(False)
            set_webkit(False, "chromium-ubo")
        stop(process)
        assert record.read_text() == "chromium-ubo\n"
        print("The former launch option kept the same sign-in and saved choices.")

        # Simulate an update extracted over an older package with a stock
        # helper. Without its runtime, the browser must report an error.
        (bundle / "cef-ubo").unlink()
        stock = root / "stock"
        stock.mkdir()
        shutil.copy2(chromium, stock / "mellowcef")
        (bundle / "cef").symlink_to(stock)
        before = requests.copy()
        process, window = open_browser("missing")
        key("t", value=base + "/article")
        window.title("127.0.0.1:" + base.rsplit(":", 1)[1] + " · Mellow Next")
        time.sleep(1)
        assert not launched(process, stock / "mellowcef") and not launched(process, chromium)
        assert requests == before
        stop(process)
        (bundle / "cef-ubo").symlink_to((BIN / "cef-ubo").resolve(strict=True))
        print("Removing the Chromium runtime blocked the request.")

        process, window = open_browser("restored")
        key("t", value=base + "/field-check")
        window.pixel(lab["GREEN"])
        assert launched(process, chromium)
        stop(process)
        print("Restoring the runtime kept the original sign-in.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, default=BIN / "mellow-desktop")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-engines-")) as temp:
        run(Path(temp).resolve(), args.desktop)
