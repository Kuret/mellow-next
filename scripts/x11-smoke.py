#!/usr/bin/env python3
"""Exercise the native Linux X11 window on a private Xvfb display."""

import argparse
import os
import runpy
import subprocess as sp
import tempfile
import time
from pathlib import Path

from PIL import ImageGrab
from wayland_test import BIN, ROOT, checked, test_directory_prefix, wait_for, window_session
from webgl_test import matches
from x11_test import (
    check_following,
    check_fullscreen,
    check_linked,
    check_site_data,
    check_typing,
    check_wheel,
    client_rect,
    locate,
    start_x,
)


def key(combo):
    checked("xdotool", "key", "--clearmodifiers", combo)
    time.sleep(0.25)


def demo(start):
    checks = runpy.run_path(ROOT / "scripts/browser-smoke.py")

    def find():
        result = sp.run(
            ["xdotool", "search", "--onlyvisible", "--class", r"^app\.mellownext$"],
            check=False,
            capture_output=True,
            timeout=3,
        )
        ids = result.stdout.decode().split()
        return ids if len(ids) == 2 else None

    def title(window, name):
        wait_for(
            lambda: (
                checked("xdotool", "getwindowname", window).decode().strip() == name
            ),
            20,
        )

    def focus(window):
        checked("xdotool", "windowactivate", "--sync", window)
        wait_for(
            lambda: checked("xdotool", "getactivewindow").decode().strip() == window
        )
        time.sleep(0.15)

    def shown(window, color):
        focus(window)
        left, top, width, height = client_rect(window)
        center = (left + width // 2, top + height // 2)
        wait_for(
            lambda: matches(
                ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).getpixel(center),
                bytes.fromhex(checks[color]),
            ),
            20,
        )

    def enter(shortcut, value):
        key(shortcut)
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    with checks["site"]() as (base, visits, _):
        proc = start("peer-1", BIN / "mellow-lab", "demo", "2")
        a, b = wait_for(find, 30)
        title(a, checks["EMPTY"])
        title(b, checks["EMPTY"])
        focus(a)
        enter("ctrl+t", base + "/ridge")
        title(a, "Marble Ridge · Mellow Next")
        shown(a, "PLUM")
        title(b, checks["EMPTY"])
        assert visits == {"/ridge": 1}, visits
        focus(b)
        key("ctrl+1")
        shown(b, "PLUM")
        enter("ctrl+l", base + "/lake")
        shown(b, "BLUE")
        title(a, "Lake journal · Mellow Next")
        shown(a, "BLUE")
        assert visits == {"/ridge": 2, "/lake": 2}, visits
        checked("xdotool", "type", "--delay", "24", checks["DRAFT"])
        shown(a, "GREEN")
        focus(b)
        key("ctrl+w")
        title(b, checks["EMPTY"])
        title(a, checks["EMPTY"])
        shown(a, "GREEN")
        assert visits == {"/ridge": 2, "/lake": 2}, visits
        key("alt+F4")
        title(a, checks["QUIT_TITLE"])
        key("Right")
        key("Return")
        focus(b)
        key("alt+F4")
        assert proc.wait(timeout=18) == 0
        print(
            "Two X11 windows followed a live address change and recovered a draft after a remote close."
        )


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
    print(f"X11 window {width}x{height} at {scale}x.")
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
            home,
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
    elif options.following:
        check_following(key, left, top, width, height, scale, title)
    elif options.typing:
        check_typing(key, window, snapshot, compare=True)
        key("alt+F4")
        wait_for(lambda: title().startswith(b"Close this window?"))
        key("Right")
        key("Return")
        assert child.wait(timeout=18) == 0
        return
    else:
        check_wheel(key, left, top, width, height, window, snapshot, pixel)
    close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scale", type=float, choices=(1, 1.25, 1.5, 2), default=1)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--fullscreen", choices=("Chromium", "Gecko"))
    group.add_argument("--demo", action="store_true")
    group.add_argument("--linked", action="store_true")
    group.add_argument("--device-sites", choices=("Chromium", "Gecko"))
    group.add_argument(
        "--following",
        action="store_true",
        help="check what a new comparison repeats before and after turning on mirroring",
    )
    group.add_argument(
        "--typing",
        action="store_true",
        help="type in new and older tabs without clicking the page, with Gecko on the headless path",
    )
    args = parser.parse_args()
    if args.typing:
        # Windows and macOS never show Gecko's own windows. Take that path.
        os.environ["MELLOW_GECKO_WAYLAND"] = "0"
    with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-x11-")) as work:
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
            if args.demo:
                demo(start)
            else:
                test(root, start, args)


if __name__ == "__main__":
    main()
    print("Window check passed.")
