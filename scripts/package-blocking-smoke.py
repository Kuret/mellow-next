#!/usr/bin/env python3
"""Check that an unpacked package blocks trackers with the lists it carries.

Everything runs without a network. The local page loads one ordinary script
and two that EasyList and EasyPrivacy block. Set MELLOW_BIN to an extracted
Linux package, or pass --windows with a ZIP to run that one under Wine.
"""

import argparse
import os
import shutil
import sys
import tempfile
import threading
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from wayland_test import BIN, ROOT, headless_display, test_directory_prefix, wait_for

TRACKERS = ("/adcount.js", "/beacon.min.js")
# The colors say which scripts ran. White is a page that never finished.
BLOCKED, LEAKED = (37, 172, 130), (201, 54, 54)
PAGE = f"""<!doctype html><title>Package check</title><body>
<script>const ran = []</script>
<script src="/control.js"></script>
{"".join(f'<script src="{path}"></script>' for path in TRACKERS)}
<script>addEventListener("load", () => {{
  if (!ran.includes("control")) return;
  document.body.style.background = ran.length > 1 ? "rgb{LEAKED}" : "rgb{BLOCKED}";
}})</script>"""


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.server.seen[self.path] += 1
        script = self.path.endswith(".js")
        name = "control" if self.path == "/control.js" else "tracker"
        body = (f'ran.push("{name}")' if script else PAGE).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/javascript" if script else "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def serve():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Site)
    server.seen = Counter()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_port}"


def check(server, page, engine, color):
    """`color` returns the middle of the page. Wait for an outcome."""
    wait_for(lambda: color() in (BLOCKED, LEAKED), 40)
    seen = server.seen
    assert color() == BLOCKED, f"{engine} ran a tracker."
    assert seen[page] == seen["/control.js"] == 1, (engine, seen)
    assert not any(seen[path] for path in TRACKERS), (engine, seen)
    seen.clear()
    print(f"{engine} blocked both trackers with the lists in the package.", flush=True)


def linux(root):
    import runpy

    from wayland_test import checked, default_engine, key

    lab = runpy.run_path(ROOT / "scripts/browser-smoke.py")
    server, base = serve()
    with headless_display(root, lab["WIDTH"], keyring=True) as start:
        env = {k: v for k, v in os.environ.items() if not k.startswith("MELLOW_")}

        def launch(package, name):
            start("keyboard-" + name, "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            browser = start(name, package / "Mellow-Next", "--data", root / f"data-{name}", env=env)
            window = lab["Window"](browser)
            window.focus()
            time.sleep(0.35)

            def color():
                x = window.get()["rect"]["x"] + 550
                return tuple(checked("grim", "-g", f"{x},140 1x1", "-t", "ppm", "-")[-3:])

            return browser, color

        browser, color = launch(BIN, "package")
        for number, engine in enumerate(("Chromium", "Gecko")):
            default_engine(bool(number))
            key("t", value=f"{base}/{engine}")
            check(server, "/" + engine, engine, color)
        key("q")
        assert browser.wait(timeout=15) == 0

        # The same package without its lists must not open a page unprotected.
        broken = root / "broken"
        broken.mkdir()
        for name in ("mellow-desktop", "Mellow-Next"):
            shutil.copy2(BIN / name, broken)
        for name in ("cef", "gecko"):
            (broken / name).symlink_to(BIN / name)
        browser, color = launch(broken, "broken")
        for number, engine in enumerate(("Chromium", "Gecko")):
            default_engine(bool(number))
            key("t", value=f"{base}/{engine}")
            time.sleep(4)
            assert not server.seen, f"{engine} opened a page without its lists. {server.seen}"
        key("q")
        assert browser.wait(timeout=15) == 0
        print("Without the lists, neither engine requested the page.", flush=True)


def windows(archive, root):
    import runpy

    from PIL import ImageGrab
    from wayland_test import checked
    from x11_test import locate, start_x

    ui = runpy.run_path(ROOT / "scripts/windows-ui.py")
    server, base = serve()
    (root / "home").mkdir(mode=0o700)
    with headless_display(root, 1440, 918) as start:
        start_x(root, start, None, 1440, 918)
        with ui["prepare"](None, archive, root, 1) as env:
            env.update(MELLOW_ACCELERATED="")
            browser, closed = ui["browser_process"](start, env, ["--data", r"C:\Check"], "package")

            def alive():
                if browser.poll() is not None:
                    raise RuntimeError("The Windows app exited.")

            _, left, top, width, height = locate(alive)
            time.sleep(0.6)

            def press(combination, count=1):
                for _ in range(count):
                    checked("xdotool", "key", "--clearmodifiers", combination)
                    time.sleep(0.25)

            def color():
                screen = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
                return screen.getpixel((left + round(width * 0.6), top + round(height * 0.5)))[:3]

            press("ctrl+t")
            checked("xdotool", "type", "--delay", "18", base + "/Chromium")
            press("Return")
            check(server, "/Chromium", "Chromium", color)
            # Inherit, Chromium and Gecko are the first choices.
            press("ctrl+e")
            press("Down", 2)
            press("Return")
            wait_for(lambda: server.seen["/Chromium"] == 1, 40)
            check(server, "/Chromium", "Gecko", color)
            press("alt+F4")
            closed(20)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--windows", type=Path, metavar="ZIP")
    args = parser.parse_args()
    if "MELLOW_OFFLINE" not in os.environ:
        # Only loopback is left. A list that is missing can't be downloaded.
        os.environ["MELLOW_OFFLINE"] = "1"
        os.execvp("bwrap", [
            "bwrap", "--dev-bind", "/", "/", "--unshare-net", "--die-with-parent",
            sys.executable, "-B", *sys.argv,
        ])
    with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-lists-")) as temp:
        folder = Path(temp).resolve()
        if args.windows:
            windows(args.windows.resolve(strict=True), folder)
        else:
            linux(folder)
    print("The package blocks with its own lists.")
