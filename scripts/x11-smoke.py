#!/usr/bin/env python3
"""Exercise the native Linux X11 window in a disposable Xvfb session."""

import argparse
import os
import tempfile
import time
from pathlib import Path

from PIL import ImageGrab
from wayland_test import BIN, checked, wait_for, window_session
from webgl_test import matches
from x11_test import (
    check_fullscreen,
    check_linked,
    check_site_data,
    check_wheel,
    locate,
    start_x,
)


def key(combo):
    checked("xdotool", "key", "--clearmodifiers", combo)
    time.sleep(0.25)


def test(root, start, options):
    home = root / "managed"
    scale = options.scale

    def open_browser(name):
        child = start(name, BIN / "mellow-desktop", "--data", home)

        def alive():
            if child.poll() is not None:
                raise RuntimeError("The browser exited during the display test.")

        return child, *locate(alive)

    def title():
        return checked("xdotool", "getwindowname", window).strip()

    def snapshot():
        return ImageGrab.grab(xdisplay=os.environ["DISPLAY"])

    def pixel(image, x, y):
        return image.getpixel((left + round(x), top + round(y)))

    def close():
        key("alt+F4")
        assert child.wait(timeout=18) == 0

    def restart():
        nonlocal child, window, left, top, width, height
        close()
        child, window, left, top, width, height = open_browser("peer-restored")

    def page_loaded():
        image = snapshot()
        return all(
            matches(pixel(image, width * x, height * 0.06), (20, 112, 208))
            for x in (0.4, 0.8)
        )

    child, window, left, top, width, height = open_browser("peer-1")
    print(f"X11 window of {width}x{height} at {scale}x.")
    if options.fullscreen:
        check_fullscreen(
            options.fullscreen, key, window, left, top, width, height, scale, snapshot
        )
    elif options.device_sites:
        check_site_data(
            options.device_sites,
            key,
            lambda: title().decode(),
            lambda: pixel(snapshot(), width - 64 * scale, 70 * scale),
            restart,
            lambda: set(home.rglob("*.owner")),
        )
    elif options.linked:
        check_linked(
            key,
            left,
            top,
            width,
            height,
            scale,
            lambda: wait_for(page_loaded, 25),
            title,
        )
    else:
        check_wheel(key, left, top, width, height, window, snapshot, pixel)
    close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scale", type=float, choices=(1, 1.25, 1.5, 2), default=1)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--fullscreen", choices=("Chromium", "Gecko"))
    group.add_argument("--linked", action="store_true")
    group.add_argument("--device-sites", choices=("Chromium", "Gecko"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mellow-x11-") as work:
        root = Path(work).resolve()
        with window_session(root, keyring=True) as start:
            os.environ.update(
                XDG_SESSION_TYPE="x11",
                XDG_CURRENT_DESKTOP="Openbox",
                GPUI_X11_SCALE_FACTOR=str(args.scale),
            )
            start_x(
                root, start, False, round(1440 * args.scale), round(918 * args.scale)
            )
            test(root, start, args)


if __name__ == "__main__":
    main()
