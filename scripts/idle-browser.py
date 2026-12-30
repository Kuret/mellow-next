#!/usr/bin/env python3
"""Measure a quiet desktop window and wake the page with a keyboard event."""

import argparse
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
    focus_window,
    headless_display,
    key,
    renderer_children,
    test_directory_prefix,
    wait_for,
    windows,
)


class Page(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        if self.path not in {f"/page-{i}" for i in range(1, 9)}:
            self.send_error(404)
            return
        number = self.path[-1]
        html = f"""<!doctype html><title>Idle {number}</title>
        <style>body{{background:#b3bfc9}}</style>
        <p>Trail {number}</p>
        <script>
        addEventListener("keydown", event => {{
          if (event.key === "ArrowDown") {{
            setTimeout(() => requestAnimationFrame(() => {{
              document.body.style.background = "#264d66";
              document.title = "Awake {number}";
            }}), 40);
          }}
        }});
        </script>""".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(html)))
        self.end_headers()
        self.wfile.write(html)


def sample(pid):
    # schedstat measures this process's main thread. The two CPU counters
    # from stat include every thread in the process, excluding children.
    proc = Path("/proc") / str(pid)
    runtime, _, slices = map(int, (proc / "schedstat").read_text().split())
    fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    return runtime, slices, int(fields[11]) + int(fields[12]), int(fields[19])


def rates(before, after, duration):
    ns, slices, ticks, started = before
    assert started == after[3]
    return {
        "main_cpu_ms_per_s": round((after[0] - ns) / 1e6 / duration, 2),
        "main_timeslices_per_s": round((after[1] - slices) / duration, 2),
        "process_cpu_ms_per_s": round((after[2] - ticks) * 1000 / os.sysconf("SC_CLK_TCK") / duration, 2),
    }


def run(root, port, args):
    cef = Path(os.environ["MELLOW_CEF_OSR"]).resolve(strict=True)
    with headless_display(root, 940, keyring=True) as start:
        start("keys", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        browser = start("desktop", BIN / "mellow-desktop", "--data", root / "managed")

        def ready(title=""):
            if browser.poll() is not None:
                raise RuntimeError(f"Desktop exited with status {browser.returncode}")
            return any(
                w["pid"] == browser.pid and w["name"].startswith(title)
                for w in windows("app.mellownext")
            )

        wait_for(ready)
        focus_window(browser.pid)
        time.sleep(0.4)
        for i in range(1, args.pages + 1):
            key("t", value=f"http://127.0.0.1:{port}/page-{i}")
            wait_for(lambda i=i: ready(f"Idle {i}"))
        time.sleep(4)
        (helper,) = renderer_children(browser, cef)
        pids = {"browser": browser.pid, "chromium": helper}
        begin = {name: sample(pid) for name, pid in pids.items()}
        started = time.monotonic()
        time.sleep(args.seconds)
        duration = time.monotonic() - started
        report = {name: rates(begin[name], sample(pid), duration) for name, pid in pids.items()}
        # Includes starting wtype, the explicit 40 ms timeout, a page frame,
        # title forwarding and polling the compositor for the new title.
        started = time.monotonic()
        checked("wtype", "-k", "Down")
        wait_for(lambda: ready(f"Awake {args.pages}"), seconds=3)
        report.update(
            wake_ms=round((time.monotonic() - started) * 1000, 1),
            seconds=round(duration, 2),
            pages=args.pages,
        )
        assert renderer_children(browser, cef) == {helper}
        key("q")
        assert browser.wait(timeout=12) == 0
        print(json.dumps(report), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pages", type=int, choices=range(1, 9), default=1)
    parser.add_argument("--seconds", type=int, default=15)
    args = parser.parse_args()
    if args.seconds < 1:
        parser.error("Use a positive number of seconds.")
    with ThreadingHTTPServer(("127.0.0.1", 0), Page) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-idle-")) as temp:
                run(Path(temp), site.server_port, args)
        finally:
            site.shutdown()


if __name__ == "__main__":
    main()
