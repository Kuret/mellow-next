#!/usr/bin/env python3
"""Check whether Linux CEF can load full uBlock Origin."""

import argparse
import hashlib
import http.server
import json
import queue
import re
import socket
import subprocess as sp
import tempfile
import threading
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# https://github.com/gorhill/uBlock/releases/tag/1.78.2
SHA256 = "2473a5c2dea1258df5e509a0ae952d605c970ceaa22170e9e6e3e01fd97a8863"
PROTOCOL = re.search(
    r'const WEB_PROTOCOL: &str = "([^"]+)"',
    (ROOT / "crates/surface/src/web.rs").read_text(),
).group(1)


class Page(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path.startswith("/result/"):
            self.server.results.put(self.path)
        body = b"""<!doctype html><title>Extension check</title><body>Probe
        <script>
        addEventListener("load", () => {
          const marker = document.body.dataset.control || "absent";
          fetch("/result" + location.pathname + "/" + marker);
        });
        </script>"""
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def extensions(root, archive):
    # Check the very same package shipped by the author. Changing its
    # manifest or exposing extra permissions would invalidate this check.
    with archive.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != SHA256:
            raise ValueError("Expected the official uBlock Origin 1.78.2 Chromium ZIP.")
        stream.seek(0)
        with zipfile.ZipFile(stream) as addon:
            addon.extractall(root)
    ubo = root / "uBlock0.chromium"
    manifest = json.loads((ubo / "manifest.json").read_bytes())
    if (
        manifest["manifest_version"] != 2
        or "webRequestBlocking" not in manifest["permissions"]
    ):
        raise ValueError(
            "Expected a Manifest V2 Chromium extension with webRequestBlocking."
        )

    control = root / "control"
    control.mkdir()
    (control / "manifest.json").write_text(
        json.dumps(
            {
                "name": "Mellow Next control",
                "version": "1.0",
                "manifest_version": 3,
                "content_scripts": [
                    {
                        "matches": ["http://127.0.0.1/*"],
                        "js": ["control.js"],
                        "run_at": "document_end",
                    }
                ],
            }
        )
    )
    (control / "control.js").write_text("document.body.dataset.control = 'loaded';")
    return f"--load-extension={control},{ubo}"


def probe(helper, archive, server, saved):
    with tempfile.TemporaryDirectory(dir="/tmp") as work:
        root = Path(work)
        profile = "Saved" if saved else "Temporary"
        env = {
            "PATH": "/usr/bin:/bin",
            "LANG": "C.UTF-8",
            "HOME": work,
            "TMPDIR": work,
            "XDG_RUNTIME_DIR": work,
            "LD_LIBRARY_PATH": str(helper.parent),
            "MELLOW_HOST_HOME": work,
            "MELLOW_MODE": PROTOCOL,
            "MELLOW_PROFILE": "1",
        }
        if saved:
            (root / "store").mkdir()
            env["MELLOW_SITES"] = str(root / "store")
        args = [
            helper,
            "--disable-background-networking",
            "--no-first-run",
            "--ozone-platform=headless",
            "--disable-gpu",
            # Without this flag the unpacked extension error dialog blocks startup.
            "--noerrdialogs",
            "--enable-logging",
            "--log-severity=warning",
            extensions(root, archive),
        ]
        child = sp.Popen(
            args,
            env=env,
            cwd=root,
            stdin=sp.PIPE,
            stdout=sp.DEVNULL,
            stderr=sp.DEVNULL,
            text=True,
        )
        try:
            for view in (1, 2):
                command = {
                    "Open": {
                        "id": view,
                        "size": {"width": 460, "height": 320},
                        "url": f"http://127.0.0.1:{server.server_port}/{view}",
                        "shield": True,
                    }
                }
                print(json.dumps(command), file=child.stdin, flush=True)
                result = server.results.get(timeout=15)
                expected = "loaded" if saved else "absent"
                if result != f"/result/{view}/{expected}":
                    raise RuntimeError(
                        f"{profile} profile returned {result} for view {view}."
                    )
            print(json.dumps("Shutdown"), file=child.stdin, flush=True)
            if child.wait(timeout=10) != 0:
                raise RuntimeError("The CEF helper exited with an error.")
        finally:
            child.stdin.close()
            if child.poll() is None:
                child.kill()
                child.wait()
        with (root / "chromium.log").open("rb") as log:
            if not any(
                b"uBlock0.chromium" in line and b"unsupported manifest version" in line
                for line in log
            ):
                raise RuntimeError(
                    "Chromium no longer reported an unsupported Manifest V2 package. Recheck extension support before shipping."
                )
        print(
            f"{profile} profile passed. The Manifest V3 control was {expected} in both tabs. Chromium rejected full uBlock Origin."
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument(
        "--helper", type=Path, default=ROOT / "target/cef/debug/mellowcef"
    )
    options = parser.parse_args()
    if any(name != "lo" for _, name in socket.if_nameindex()):
        parser.error("Use a private network namespace with only loopback enabled.")
    with http.server.HTTPServer(("127.0.0.1", 0), Page) as server:
        server.results = queue.Queue()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for saved in (True, False):
                probe(
                    options.helper.resolve(strict=True), options.archive, server, saved
                )
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
