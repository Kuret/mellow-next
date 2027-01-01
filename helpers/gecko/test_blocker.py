"""Loopback tests against the staged Gecko binary and its real helper pipe."""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import threading
import time
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FIREFOX = ROOT / "target/gecko-build/linux/dist/firefox/firefox"
LIBRARY = ROOT / "resources/ublock/library.json"
COMPILER = ROOT / "helpers/blocker-extension/target/release/fixture"
TOKEN = "a" * 48
MARK = "protected-overlay-never-on-disk"
FILTERS = """
/blocked.js$script
/replace.js$script,redirect=noop.js
/clean?$removeparam=tracking
/stop-here$document
127.0.0.1##.sponsor
127.0.0.1##+js(set-constant, mellowTest, true)
127.0.0.1##+js(window.badMarker=true)
"""


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.server.requests.append((self.path, self.headers.get("Cookie"), time.monotonic()))
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Set-Cookie", "login=kept; Path=/; Max-Age=86400")
        self.send_header("Content-Type", "application/javascript" if ".js" in self.path else "text/html")
        self.end_headers()
        if self.path.startswith("/page"):
            self.wfile.write(b"""<!doctype html><script>window.early = !!window.mellowTest</script>
                <div class="sponsor" style="display:block!important">ad</div>
                <script src="/wait.js"></script><script src="/blocked.js"></script>
                <script src="/replace.js"></script>
                <script>fetch('/clean?tracking=x&keep=1');
                fetch('/done/' + [window.early, getComputedStyle(document.querySelector('div')).display,
                      !!window.badMarker].join('/'))</script>""")
        if self.path == "/wait.js":
            self.server.resume.wait(8)


class Pipe:
    def __init__(self, stream, proc):
        self.stream, self.proc = stream, proc
        self.reader = stream.makefile("rb")

    def send(self, command):
        self.stream.sendall(json.dumps(command).encode() + b"\n")

    def open(self, url):
        self.send({"Open": {"id": 1, "url": url, "size": {"width": 640, "height": 480, "scale": 1024}, "shield": True}})

    def until(self, key):
        deadline = time.monotonic() + 10
        read = self.reader.read
        while time.monotonic() < deadline:
            head = read(8)
            assert len(head) == 8, (head, self.proc.poll())
            tag = head[4:]
            if tag == b"MLP1":
                assert key == "Prepare"
                return
            if tag == b"MLE1":
                event = json.loads(read(int.from_bytes(read(4), "little")))
                if isinstance(event, dict) and key in event:
                    return event[key]
            elif tag in (b"MLW1", b"MLW2"):
                w, h = struct.unpack("<II", read(8))
                read(w * h * 4)
            else:
                raise AssertionError(head)
        raise TimeoutError(key)


class Gecko(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.profile = self.home / "profile"
        self.profile.mkdir()
        (self.home / "transfers").mkdir()
        self.site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
        self.site.requests = []
        self.site.resume = threading.Event()
        self.site.resume.set()
        threading.Thread(target=self.site.serve_forever, daemon=True).start()
        self.addCleanup(self.site.server_close)
        self.addCleanup(self.site.shutdown)
        self.url = f"http://127.0.0.1:{self.site.server_port}/page"

    @contextlib.contextmanager
    def run_gecko(self, binary=FIREFOX, private=False):
        prefs = (HERE / "prefs.js").read_text() + '\nuser_pref("browser.dom.window.dump.enabled", true);\n'
        if private:
            prefs += 'user_pref("browser.privatebrowsing.autostart", true);\n'
        (self.profile / "user.js").write_text(prefs)
        with socket.create_server(("127.0.0.1", 0)) as server:
            server.settimeout(12)
            env = dict(os.environ, HOME=str(self.home), MELLOW_HOST_HOME=str(self.home),
                       MOZ_HEADLESS="1", MOZ_CRASHREPORTER_DISABLE="1",
                       MELLOW_SURFACE=f"v4:{server.getsockname()[1]}:{TOKEN}",
                       MELLOW_BLOCKING_DIR=str(self.home), MELLOW_BLOCKING_LIBRARY=str(LIBRARY))
            self.start = time.monotonic()
            proc = subprocess.Popen([binary, "--no-remote", "--headless", "--profile", self.profile,
                                     "--kiosk", "about:blank"], env=env)
            try:
                with server.accept()[0] as stream:
                    stream.settimeout(10)
                    self.assertEqual(stream.recv(48, socket.MSG_WAITALL), TOKEN.encode())
                    pipe = Pipe(stream, proc)
                    try:
                        yield pipe
                    finally:
                        if proc.poll() is None:
                            with contextlib.suppress(OSError):
                                pipe.send("Shutdown")
                        pipe.reader.close()
            finally:
                try:
                    proc.wait(6)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()

    def rules(self, generation=1, off=False):
        if not hasattr(self, "base"):
            rules = subprocess.check_output([COMPILER], input=FILTERS.encode())
            self.base = hashlib.sha256(rules).hexdigest()
            (self.home / (self.base + ".rules")).write_bytes(rules)
        sites = [{"host": "127.0.0.1", "exact": True, "on": False}] if off else []
        return {"Rules": {"generation": generation, "base": self.base, "overlay": {
            "enabled": True, "rules": "||" + MARK + ".test^", "sites": sites, "trusted": False}}}

    def wait(self, path):
        for _ in range(500):
            if any(p.startswith(path) for p, *_ in self.site.requests):
                return
            time.sleep(0.01)
        self.fail((path, self.site.requests))

    def test_bad_rules(self):
        self.base = "a" * 64
        for contents in (None, b"damaged"):
            if contents:
                (self.home / (self.base + ".rules")).write_bytes(contents)
            with self.run_gecko() as pipe:
                pipe.send(self.rules())
                pipe.send({"Prepare": 1})
                pipe.open(self.url)
                self.assertEqual(pipe.proc.wait(10), 226)
            self.assertEqual(self.site.requests, [])

    def test_gate(self):
        with self.run_gecko() as pipe:
            pipe.send({"Prepare": 1})
            pipe.open(self.url)
            time.sleep(1)
            self.assertEqual(self.site.requests, [])
            self.assertEqual(pipe.proc.wait(10), 226)

    def test_private_update(self):
        self.site.resume.clear()
        rules = self.rules()
        with self.run_gecko(private=True) as pipe:
            pipe.send(rules)
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.open(self.url)
            self.wait("/wait.js")
            before = time.monotonic()
            pipe.send(self.rules(2, off=True))
            while pipe.until("RulesApplied") != 2:
                pass
            print("update ms", (time.monotonic() - before) * 1000)
            self.site.resume.set()
            self.wait("/done/true/none/false")
            self.wait("/clean?keep=1")
            paths = [p for p, *_ in self.site.requests]
            self.assertNotIn("/blocked.js", paths)
            self.assertNotIn("/replace.js", paths)
            pipe.send({"Send": {"id": 1, "command": {"Web": {"Reload": {"fresh": True}}}}})
            self.wait("/done/false/block/false")
            self.wait("/blocked.js")
        for file in self.home.rglob("*"):
            if file.is_file():
                self.assertNotIn(MARK.encode(), file.read_bytes(), str(file))

    @unittest.skipUnless((ROOT / "target/prior-gecko/firefox").exists(), "stage previous release")
    def test_upgrade(self):
        old = self.profile / "extensions/uBlock0@raymondhill.net.xpi"
        with self.run_gecko(ROOT / "target/prior-gecko/firefox") as pipe:
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.open(self.url)
            self.wait("/done/")
            print("prior ms", (self.site.requests[0][2] - self.start) * 1000)
        self.assertTrue(old.exists())
        self.site.requests.clear()
        rules = self.rules()
        with self.run_gecko() as pipe:
            pipe.send(rules)
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            self.assertFalse(old.exists())
            pipe.open(self.url)
            self.wait("/done/true/none/false")
            self.assertIn("login=kept", self.site.requests[0][1] or "")
            self.assertFalse(any(p == "/blocked.js" for p, *_ in self.site.requests))


if __name__ == "__main__":
    unittest.main()
