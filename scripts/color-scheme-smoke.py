#!/usr/bin/env python3
"""Check that pages follow the desktop portal's light or dark preference.

Real browser windows run on a private display and a private session bus. The
test owns the portal, so your own desktop settings are never read or changed.
"""

import argparse
import os
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from PIL import Image, ImageGrab
from wayland_test import (
    BIN,
    ROOT,
    checked,
    default_engine,
    headless_display,
    test_directory_prefix,
    key,
    wait_for,
    window_session,
)
from x11_test import start_x

WIDTH, HEIGHT = 1170, 772
# Each document has its own ID, so a reload cannot pass for a live change.
PAGE = b"""<!doctype html><title>Trail</title>
<style>:root { color-scheme: light dark }</style><script>
const dark = matchMedia("(prefers-color-scheme: dark)");
const id = Math.random().toString(36).slice(2);
let changes = 0;
const tell = () => fetch(`/seen?page=${location.pathname.slice(1)}&id=${id}&changes=${changes}&scheme=${dark.matches ? "dark" : "light"}`);
dark.addEventListener("change", () => { changes++; tell() });
tell();
</script>"""


@contextmanager
def site():
    seen = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            url = urlsplit(self.path)
            if url.path == "/seen":
                query = {k: v[0] for k, v in parse_qs(url.query).items()}
                seen.append((query["page"], query["scheme"], int(query["changes"]), query["id"]))
                self.send_response(204)
                self.end_headers()
                return
            self.send_response(200 if url.path != "/favicon.ico" else 404)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(PAGE)

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield f"http://127.0.0.1:{server.server_port}", seen
    finally:
        server.shutdown()


class Desk:
    def __init__(self, root, start, seen, snapshot):
        self.root, self.start, self.seen, self.snapshot = root, start, seen, snapshot
        self.ids = {}

    def portal(self, value):
        (self.root / "scheme").write_text(value)
        if not (self.root / "settings-ready").exists():
            self.start("settings", sys.executable, ROOT / "scripts/tests/settings_portal.py")
            wait_for((self.root / "settings-ready").exists)

    def open(self, name, *args, **extra):
        env = os.environ.copy()
        env.pop("MELLOW_COLOR_SCHEME", None)
        env.update(extra)
        return self.start(
            name, BIN / "mellow-desktop", "--data", self.root / f"{name}-data", *args, env=env
        )

    def reports(self, page):
        return [entry[1:] for entry in self.seen if entry[0] == page]

    def expect(self, page, scheme, changes):
        """The page's newest report, still from the document it first loaded."""
        try:
            wait_for(lambda: self.reports(page) and self.reports(page)[-1][:2] == (scheme, changes), 15)
        except TimeoutError:
            raise AssertionError(f"Expected {page} {scheme} {changes}, got {self.reports(page)}") from None
        assert len({entry[2] for entry in self.reports(page)}) == 1, "The page reloaded."

    def canvas(self, scheme):
        def painted():
            # The lower middle of the window holds the page and no text.
            r, g, b = self.snapshot().getpixel((WIDTH * 2 // 3, HEIGHT * 3 // 4))[:3]
            return max(r, g, b) <= 0x48 if scheme == "dark" else min(r, g, b) >= 0xF0

        wait_for(painted, 15)


def follow(desk, base, *, typing):
    desk.portal("dark")
    # An incoming link starts the browser and its first helper together.
    browser = desk.open("first", "--preview", f"{base}/preview")
    desk.expect("preview", "dark", 0)
    assert desk.reports("preview")[0][:2] == ("dark", 0), "The first page started light."
    desk.canvas("dark")
    desk.portal("light")
    desk.expect("preview", "light", 1)
    desk.canvas("light")
    desk.portal("dark")
    desk.expect("preview", "dark", 2)
    desk.portal("none")
    desk.expect("preview", "light", 3)
    print("A cold start from a link and three live changes matched the portal.")
    browser.terminate()
    browser.wait(timeout=15)

    desk.portal("dark")
    forced = desk.open("forced", "--preview", f"{base}/forced", MELLOW_COLOR_SCHEME="light")
    desk.expect("forced", "light", 0)
    desk.portal("light")
    desk.portal("dark")
    time.sleep(1)
    assert len(desk.reports("forced")) == 1
    print("MELLOW_COLOR_SCHEME won over the portal.")
    forced.terminate()
    forced.wait(timeout=15)
    if typing:
        tabs(desk, base)


def tabs(desk, base):
    desk.start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
    time.sleep(0.25)
    browser = desk.open("tabs")
    time.sleep(2.5)
    key("t", value=f"{base}/chromium")
    desk.expect("chromium", "dark", 0)
    default_engine(True)
    key("t", value=f"{base}/gecko")
    desk.expect("gecko", "dark", 0)
    desk.portal("light")
    desk.expect("gecko", "light", 1)
    desk.canvas("light")
    print("A Gecko tab followed while a Chromium tab stayed in the background.")
    # A dark look for the sidebar has no say over pages, and the reverse.
    before = len(desk.seen)
    key("t", value="> appearance")
    checked("wtype", "-s", "150", *["-k", "Down", "-s", "80"] * 3, "-k", "Return", "-s", "500")

    def dusk():
        r, g, b = desk.snapshot().getpixel((12, HEIGHT // 2))[:3]
        return max(r, g, b) < 0x70

    wait_for(dusk)
    desk.canvas("light")
    time.sleep(0.7)
    assert all(entry[1] == "light" for entry in desk.seen[before:]), desk.seen[before:]
    print("A dark look kept pages light.")
    browser.terminate()
    browser.wait(timeout=15)


@contextmanager
def display(root, x11):
    if x11:
        with window_session(root, keyring=True) as start:
            start_x(root, start, False, WIDTH, HEIGHT)
            yield start, lambda: ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
        return
    with headless_display(root, WIDTH, HEIGHT, keyring=True) as start:

        def snapshot():
            checked("grim", root / "screen.png")
            with Image.open(root / "screen.png") as image:
                return image.convert("RGB")

        yield start, snapshot


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--x11", action="store_true", help="use Xvfb and Openbox")
    args = parser.parse_args()
    with (
        tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-browser-"), ignore_cleanup_errors=True) as path,
        site() as (base, seen),
    ):
        root = Path(path)
        with display(root, args.x11) as (start, snapshot):
            desk = Desk(root, start, seen, snapshot)
            try:
                follow(desk, base, typing=not args.x11)
            except BaseException:
                keep = os.environ.get("MELLOW_TEST_FAILURE")
                if keep:
                    snapshot().save(keep)
                print("Reports", seen)
                for name in ("first", "forced", "tabs"):
                    if (root / name).is_file():
                        print(name, (root / name).read_text(errors="replace")[-800:])
                raise


if __name__ == "__main__":
    main()
    print("Window check passed.")
