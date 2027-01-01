#!/usr/bin/env python3
"""Open the first WebKit tab of a new profile after its lists were compiled.

The desktop compiles the filter lists for WebKitGTK before a tab needs them.
Without that, the first page waits for WebKit's compiler, which takes seconds.
"""

import json
import os
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from wayland_test import (
    BIN,
    checked,
    default_engine,
    focus_window,
    headless_display,
    key,
    test_directory_prefix,
    wait_for,
    windows,
)

# The request took about one second with the lists ready and ten without.
# This leaves room for a loaded machine and still tells the two apart.
FIRST_REQUEST = 5
COMPILED = 120
PAGE = b"""<!doctype html><title>First tab</title>
<script src="/ads/cbr.js"></script><script src="/plain.js"></script>"""


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        agent = self.headers.get("User-Agent", "")
        self.server.requests.append((time.monotonic(), self.path, agent))
        script = self.path.endswith(".js")
        body = b"document.title += ' ready'" if self.path == "/plain.js" else PAGE
        self.send_response(200)
        self.send_header("Content-Type", "text/javascript" if script else "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Stages:
    """When each step before the first tab started and ended, in seconds."""

    def __init__(self, browser, root):
        self.browser, self.root = browser, root
        self.began = time.monotonic()
        self.times = {}
        self.running = {}
        self.conversions = 0

    def note(self, name):
        self.times.setdefault(name, round(time.monotonic() - self.began, 2))

    def children(self):
        found = {}
        for path in Path(f"/proc/{self.browser.pid}/task").glob("*/children"):
            try:
                for child in path.read_text().split():
                    found[child] = Path(f"/proc/{child}/cmdline").read_bytes()
            except OSError:
                continue
        return found

    def look(self):
        """Poll often. True once every list is compiled."""
        if self.browser.poll() is not None:
            log = (self.root / "desktop").read_text(errors="replace")[-800:]
            raise RuntimeError(
                f"The desktop application stopped ({self.browser.returncode}). {log}"
            )
        children = self.children()
        for pid, line in children.items():
            # Just after its start a child still has its parent's arguments.
            if pid in self.running:
                continue
            if b"--compile-ahead" in line:
                name = "compile"
            elif b"--compile-filter-lists" in line:
                self.conversions += 1
                name = f"conversion {self.conversions}"
            else:
                continue
            self.running[pid] = name
            self.note(f"{name} started")
        for pid in [pid for pid in self.running if pid not in children]:
            self.note(f"{self.running.pop(pid)} ended")
        done = any(self.root.glob("managed/blocking/webkit/*/complete.json"))
        if done:
            self.note("lists ready")
        return done


def run(root, site):
    with headless_display(root, 940, keyring=True) as start:
        start("keys", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        browser = start(
            "desktop", BIN / "mellow-desktop", "--data", root / "managed",
            env={**os.environ, "HOME": str(root / "home")},
        )
        stages = Stages(browser, root)

        def shown(title=""):
            stages.look()
            return any(
                w["pid"] == browser.pid and w["name"].startswith(title)
                for w in windows("app.mellownext")
            )

        wait_for(shown, seconds=30)
        stages.note("window")
        try:
            wait_for(stages.look, seconds=COMPILED)
        except TimeoutError:
            raise RuntimeError(f"No compiled lists before the first tab. {stages.times}") from None
        print(json.dumps(stages.times), flush=True)

        focus_window(browser.pid)
        # A new profile can ask about cookie notices first.
        checked("wtype", "-s", "400", "-k", "Escape", "-s", "300")
        default_engine(False, webkit=True)
        opened = time.monotonic()
        key("t", value=f"http://127.0.0.1:{site.server_port}/page")
        try:
            wait_for(lambda: site.requests, seconds=60)
        except TimeoutError:
            log = (root / "desktop").read_text(errors="replace")[-800:]
            raise RuntimeError(f"No request from the first WebKit tab. {log}") from None
        at, path, agent = site.requests[0]
        assert path == "/page", path
        assert "AppleWebKit" in agent and "Chrome/" not in agent, agent
        waited = at - opened
        wait_for(lambda: shown("First tab ready"), seconds=20)
        paths = [path for _, path, _ in site.requests]
        assert "/plain.js" in paths and "/ads/cbr.js" not in paths, paths
        assert waited < FIRST_REQUEST, f"WebKit took {waited:.1f} seconds to send its first request."
        key("q")
        assert browser.wait(timeout=15) == 0
        print(f"WebKit sent its first request after {waited:.2f} seconds.")
        print("Window check passed.")


def main():
    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        site.requests = []
        threading.Thread(target=site.serve_forever, daemon=True).start()
        try:
            prefix = test_directory_prefix("ahead-")
            with tempfile.TemporaryDirectory(prefix=prefix) as temp:
                run(Path(temp), site)
        finally:
            site.shutdown()


if __name__ == "__main__":
    main()
