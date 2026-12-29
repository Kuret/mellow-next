#!/usr/bin/env python3
"""Exercise the Linux Applications listing in a disposable desktop session."""

import argparse
import os
import subprocess as sp
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from wayland_test import (
    BIN,
    checked,
    close_window,
    headless_display,
    key,
    test_directory_prefix,
    wait_for,
    window_session,
    windows,
)


def check(root, start, x11):
    if (
        Path(os.environ["HOME"]) != root / "home"
        or Path(os.environ["XDG_DATA_HOME"]) != root / "data"
    ):
        raise RuntimeError("The test needs a private home and applications folder.")
    config = root / "config"
    config.mkdir(exist_ok=True)
    entry = root / "data/applications/app.mellownext.desktop"
    defaults = config / "mimeapps.list"
    saved = b"[Default Applications]\nx-scheme-handler/http=other.desktop;\nx-scheme-handler/https=other.desktop;\n"
    defaults.write_bytes(saved)
    child = start("peer-1", BIN / "Mellow-Next")

    def title(expected):
        def match():
            if child.poll() is not None:
                raise RuntimeError("The browser exited during the menu check.")
            if x11:
                return (
                    checked("xdotool", "getwindowname", window).decode().strip()
                    == expected
                )
            found = windows("app.mellownext")
            return (
                len(found) == 1
                and found[0]["pid"] == child.pid
                and found[0]["name"] == expected
            )

        wait_for(match, 20)

    def send(command):
        if x11:
            checked("xdotool", "key", "--clearmodifiers", command)
        else:
            checked("wtype", "-k", command)
        time.sleep(0.18)

    def review():
        if x11:
            send("ctrl+t")
            checked("xdotool", "type", "--delay", "18", ">linux web links")
            send("Return")
        else:
            key("t", value=">linux web links")
            time.sleep(0.22)

    def choose():
        send("Down")
        send("Return")

    if x11:
        from x11_test import locate

        window, *_ = locate(child.poll)
    else:
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
    title("Mellow Next")
    time.sleep(0.35)
    review()
    assert not entry.exists()
    send("Escape")
    assert not entry.exists()
    review()
    choose()
    wait_for(entry.is_file)
    checked("desktop-file-validate", entry)
    assert defaults.read_bytes() == saved
    cache = entry.with_name("mimeinfo.cache")
    wait_for(lambda: cache.exists() and b"app.mellownext.desktop" in cache.read_bytes())
    for scheme in ("http", "https"):
        assert b"app.mellownext.desktop" in checked(
            "gio", "mime", f"x-scheme-handler/{scheme}"
        )
    send("Escape")

    # A launcher click with no URL should activate the original window,
    # including after it has stopped painting while minimized on X11.
    if x11:
        checked("xdotool", "windowminimize", "--sync", window)
    checked(BIN / "Mellow-Next", "--desktop-link")
    if x11:
        wait_for(
            lambda: checked("xprop", "-root", "_NET_ACTIVE_WINDOW")
            .decode()
            .strip()
            .endswith(hex(int(window)))
        )
    title("Mellow Next")

    visits = []
    path = "/walk/a%20b?x=3&y=%2B"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != path:
                self.send_error(404)
                return
            visits.append(self.headers.get("Cookie"))
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Set-Cookie", "preview=1; Path=/")
            self.end_headers()
            self.wfile.write(b"<!doctype html><title>Outside</title><p>Lake trail</p>")

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        loop = threading.Thread(target=server.serve_forever)
        loop.start()
        try:
            url = f"http://127.0.0.1:{server.server_port}{path}#ridge"
            for count in (1, 2):
                sp.run(
                    ["gio", "launch", entry, url],
                    check=True,
                    timeout=15,
                    stdout=sp.DEVNULL,
                    stderr=sp.DEVNULL,
                )
                title("Preview · Mellow Next")
                wait_for(lambda count=count: len(visits) == count, 15)
                if count == 1:
                    checked(BIN / "Mellow-Next")
                    title("Preview · Mellow Next")
                time.sleep(0.3)
                send("Escape")
                title("Mellow Next")
        finally:
            server.shutdown()
            loop.join()
    assert visits == [None, None], visits
    review()
    choose()
    assert entry.is_file()
    choose()
    wait_for(lambda: not entry.exists())
    wait_for(
        lambda: cache.exists() and b"app.mellownext.desktop" not in cache.read_bytes()
    )
    assert defaults.read_bytes() == saved
    if x11:
        send("alt+F4")
    else:
        close_window(child.pid)
    assert child.wait(timeout=15) == 0
    print(
        "GIO opened two links in separate Previews. Adding and removing the listing left both defaults intact."
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--x11", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(
        prefix=test_directory_prefix("mellow-links-")
    ) as work:
        root = Path(work).resolve()
        if args.x11:
            from x11_test import start_x

            with window_session(root, keyring=True) as start:
                os.environ.update(XDG_SESSION_TYPE="x11", XDG_CURRENT_DESKTOP="Openbox")
                start_x(root, start, False, 1440, 918)
                check(root, start, True)
        else:
            with headless_display(root, 1280, 850, keyring=True) as start:
                os.environ["HOME"] = str(root / "home")
                check(root, start, False)


if __name__ == "__main__":
    main()
