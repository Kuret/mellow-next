"""Loopback tests against the staged Gecko binary and its real helper pipe."""

import contextlib
import hashlib
import http.server
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path, PureWindowsPath
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
FIREFOX = Path(
    os.environ.get(
        "MELLOW_GECKO", ROOT / "target/gecko-build/linux/dist/firefox/firefox"
    )
)
PRIOR = Path(
    os.environ.get(
        "MELLOW_GECKO_PRIOR",
        ROOT / "target/prior-windows/firefox.exe"
        if FIREFOX.suffix == ".exe"
        else ROOT / "target/prior-gecko/firefox",
    )
)
LIBRARY = ROOT / "resources/ublock/library.json"
COMPILER = ROOT / "helpers/blocker-extension/target/release/fixture"
TOKEN = "a" * 48
MARK = "protected-overlay-never-on-disk"
FILTERS = """
/blocked.js$script
/replace.js$script,redirect=noop.js
/cross-api.js$xmlhttprequest,redirect=noop.js
/cross-module.js$script,redirect=noop.js
/clean?$removeparam=tracking
/stop-here$document
/worker-ad/$xmlhttprequest
127.0.0.1##.sponsor
127.0.0.1##+js(set-constant, mellowTest, true)
127.0.0.1##+js(window.badMarker=true)
"""


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.server.requests.append(
            (self.path, self.headers.get("Cookie"), time.monotonic())
        )
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Set-Cookie", "login=kept; Path=/; Max-Age=86400")
        self.send_header(
            "Content-Type",
            "application/javascript" if ".js" in self.path else "text/html",
        )
        self.end_headers()
        if self.path == "/cross":
            self.wfile.write(b"""<!doctype html><body><script>
                const root = "http://ads.doubleclick.net:" + location.port;
                const valid = text => text.includes("use strict");
                async function load(credentials) {
                  const api = root + "/cross-api.js?" + credentials;
                  const get = fetch(api + "-fetch", {credentials})
                    .then(r => r.ok && !r.redirected && r.type === "cors" &&
                      r.url === api + "-fetch" && r.text()).then(valid).catch(() => false);
                  const xhr = new Promise(resolve => {
                    const x = new XMLHttpRequest();
                    x.open("GET", api + "-xhr");
                    x.withCredentials = credentials === "include";
                    x.onloadend = () => resolve(x.status === 200 && x.responseURL === api + "-xhr" && valid(x.responseText));
                    x.send();
                  });
                  const script = new Promise(resolve => {
                    const el = document.createElement("script");
                    el.type = "module";
                    el.crossOrigin = credentials === "include" ? "use-credentials" : "anonymous";
                    el.src = root + "/cross-module.js?" + credentials;
                    el.onload = () => resolve(true);
                    el.onerror = () => resolve(false);
                    document.body.append(el);
                  });
                  return Promise.all([get, xhr, script]);
                }
                Promise.all([load("omit"), load("include")]).then(results => {
                  const entries = performance.getEntriesByType("resource")
                    .filter(e => e.name.includes("cross-") || e.name.startsWith("moz-extension:"));
                  const original = entries.every(e => e.name.startsWith(root + "/cross-"));
                  fetch("/done/cross/" + results.flat().map(Number).join("") +
                        "/" + entries.length + "/" + original);
                });
                </script>""")
        if self.path.startswith("/measure/"):
            self.wfile.write(b"""<!doctype html><body><p>Read</p>
                <script>window.onload=()=>fetch('/done'+location.pathname)</script>""")
        if self.path == "/default":
            self.wfile.write(
                f"""<!doctype html><script src="http://ads.doubleclick.net:{self.server.server_port}/creative"></script>
                             <script>fetch('/done/default')</script>""".encode()
            )
        if self.path.startswith("/page"):
            self.wfile.write(b"""<!doctype html><script>window.early = !!window.mellowTest</script>
                <div class="sponsor" style="display:block!important">ad</div>
                <script src="/wait.js"></script><script src="/blocked.js"></script>
                <script src="/replace.js"></script>
                <script>fetch('/clean?tracking=x&keep=1');
                fetch('/done/' + [window.early, getComputedStyle(document.querySelector('div')).display,
                      !!window.badMarker].join('/'))</script>""")
        if self.path.startswith("/workers/"):
            # Registrations outlive a page. Give every visit its own worker.
            self.wfile.write(b"""<!doctype html><body><script>
                const name = location.pathname.split("/")[2];
                navigator.serviceWorker.register("/service.js?" + name, {scope: "/scope/" + name + "/"})
                  .then(() => "registered", e => e.name)
                  .then(result => fetch("/done/service/" + name + "/" + result));
                const shared = new SharedWorker("/shared.js?" + name);
                shared.onerror = () => fetch("/done/shared/" + name + "/failed");
                </script>""")
        if self.path.startswith(("/service.js", "/shared.js")):
            self.wfile.write(b"""
                const name = location.search.slice(1);
                const kind = location.pathname.slice(1, -3);
                const get = path => fetch(path + kind + "/" + name).catch(() => {});
                const run = () => get("/worker-ad/").then(() => get("/worker-control/"));
                if (kind === "shared") run();
                else addEventListener("install", e => e.waitUntil(run()));
                """)
        if self.path == "/wait.js":
            self.server.resume.wait(8)


class Pipe:
    def __init__(self, stream, proc):
        self.stream, self.proc = stream, proc
        self.reader = stream.makefile("rb")

    def send(self, command):
        self.stream.sendall(json.dumps(command).encode() + b"\n")

    def open(self, url, view=1, space=None):
        self.send(
            {
                "Open": {
                    "id": view,
                    **({"space": space} if space else {}),
                    "url": url,
                    "size": {"width": 640, "height": 480, "scale": 1024},
                    "shield": True,
                }
            }
        )

    def until(self, key, *, forbidden=(), view=1):
        deadline = time.monotonic() + 10
        read = self.reader.read
        while time.monotonic() < deadline:
            head = read(8)
            assert len(head) == 8, (head, self.proc.poll())
            tag = head[4:]
            route = int.from_bytes(head[:4], "little")
            if route == 0 and key == "Closed":
                assert int.from_bytes(tag, "little") == view, (tag, view)
                return
            if tag == b"MLP1":
                assert key == "Prepare"
                return
            if tag == b"MLE1":
                event = json.loads(read(int.from_bytes(read(4), "little")))
                if isinstance(event, dict):
                    assert not set(event).intersection(forbidden), event
                if isinstance(event, dict) and key in event:
                    assert route == view, (route, view, key)
                    return event[key]
            elif tag in (b"MLW1", b"MLW2"):
                w, h = struct.unpack("<II", read(8))
                read(w * h * 4)
            else:
                raise AssertionError(head)
        raise TimeoutError(key)


@unittest.skipUnless(os.getenv("MELLOW_GECKO_WINDOWS_PACKAGE"), "Windows package")
class Windows(unittest.TestCase):
    def test_host_paths(self):
        # Keep the packaged helper fixed while testing the current Windows
        # host. This catches changes to shipped() and Files::configure even
        # when the packaged desktop predates them.
        command = [
            sys.executable,
            "-B",
            ROOT / "scripts/windows-smoke.py",
            os.environ["MELLOW_GECKO_WINDOWS_PACKAGE"],
            "--filter",
            "filter_probe::first_page",
        ]
        if binary := os.getenv("MELLOW_GECKO_WINDOWS_WEB"):
            command.extend(["--binary", binary])
        subprocess.run(command, env={**os.environ, "CARGO_BUILD_JOBS": "4"}, check=True)


class Gecko(unittest.TestCase):
    def setUp(self):
        parent = "/var/tmp"
        if FIREFOX.suffix == ".exe" and os.environ.get("WINEPREFIX"):
            parent = Path(os.environ["WINEPREFIX"]) / "drive_c"
        tmp = tempfile.TemporaryDirectory(dir=parent)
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
        prefs = (
            HERE / "prefs.js"
        ).read_text() + '\nuser_pref("browser.dom.window.dump.enabled", true);\n'
        prefs += 'user_pref("network.dns.localDomains", "ads.doubleclick.net,example.org");\n'
        if private:
            prefs += 'user_pref("browser.privatebrowsing.autostart", true);\n'
        (self.profile / "user.js").write_text(prefs)
        with socket.create_server(("127.0.0.1", 0)) as server:
            server.settimeout(0.25)
            env = dict(
                os.environ,
                HOME=str(self.home),
                MELLOW_HOST_HOME=str(self.home),
                MOZ_HEADLESS="1",
                MOZ_CRASHREPORTER_DISABLE="1",
                MELLOW_SURFACE=f"v4:{server.getsockname()[1]}:{TOKEN}",
                MELLOW_BLOCKING_DIR=str(self.home),
                MELLOW_BLOCKING_LIBRARY=str(LIBRARY),
            )
            command = [binary]
            profile = self.profile
            if binary.suffix == ".exe":
                # Run under the caller's disposable Wine prefix only.
                if not os.environ.get("WINEPREFIX"):
                    raise RuntimeError("WINEPREFIX")

                def winpath(path):
                    path = Path(path).resolve()
                    drive = Path(os.environ["WINEPREFIX"]).resolve() / "drive_c"
                    if path.is_relative_to(drive):
                        return str(PureWindowsPath("C:/") / path.relative_to(drive))
                    return str(PureWindowsPath("Z:" + str(path)))

                command = ["wine", winpath(binary), "--wait-for-browser"]
                profile = winpath(profile)
                for key in ("USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"):
                    env[key] = winpath(self.home)
                for key in (
                    "MELLOW_HOST_HOME",
                    "MELLOW_BLOCKING_DIR",
                    "MELLOW_BLOCKING_LIBRARY",
                ):
                    env[key] = winpath(env[key])
            self.start = time.monotonic()
            proc = subprocess.Popen(
                [
                    *command,
                    "--no-remote",
                    "--headless",
                    "--profile",
                    profile,
                    "--kiosk",
                    "about:blank",
                ],
                env=env,
            )
            try:
                while True:
                    try:
                        connection, _ = server.accept()
                        break
                    except TimeoutError:
                        self.assertIsNone(proc.poll(), binary)
                        if time.monotonic() - self.start >= 60:
                            raise
                with connection as stream:
                    stream.settimeout(20)
                    self.assertEqual(
                        stream.recv(48, socket.MSG_WAITALL), TOKEN.encode()
                    )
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
        return {
            "Rules": {
                "generation": generation,
                "base": self.base,
                "overlay": {
                    "enabled": True,
                    "rules": "||" + MARK + ".test^",
                    "sites": sites,
                    "trusted": False,
                },
            }
        }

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

    @unittest.skipUnless(
        FIREFOX.suffix == ".exe" or (ROOT / "target/default.rules").is_file(),
        "compile the default lists",
    )
    def test_defaults(self):
        if FIREFOX.suffix == ".exe":
            # Use the packaged desktop's mellow-host to locate the library,
            # compile the shipped lists and start Firefox. A hand-built
            # MELLOW_BLOCKING_LIBRARY here masked a Windows separator bug.
            archive = Path(os.environ["MELLOW_GECKO_WINDOWS_PACKAGE"]).resolve(
                strict=True
            )
            with ZipFile(archive) as package:
                omni = FIREFOX.parent / "browser/omni.ja"
                self.assertEqual(
                    hashlib.sha256(package.read("gecko/browser/omni.ja")).digest(),
                    hashlib.sha256(omni.read_bytes()).digest(),
                )
            subprocess.run(
                [
                    sys.executable,
                    "-B",
                    ROOT / "scripts/package-blocking-smoke.py",
                    "--windows",
                    archive,
                ],
                check=True,
                timeout=300,
            )
            return
        data = (ROOT / "target/default.rules").read_bytes()
        self.base = hashlib.sha256(data).hexdigest()
        (self.home / (self.base + ".rules")).write_bytes(data)
        for i in range(int(os.getenv("MELLOW_GECKO_STARTS", "1"))):
            self.site.requests.clear()
            with self.run_gecko() as pipe:
                connected = time.monotonic()
                pipe.send(self.rules())
                pipe.send({"Prepare": 1})
                pipe.until("Prepare")
                prepared = time.monotonic()
                pipe.open(self.url.replace("/page", "/default"))
                self.wait("/done/default")
                self.assertNotIn("/creative", [p for p, *_ in self.site.requests])
                self.assertEqual(pipe.until("RulesApplied"), 1)
                pipe.until("Address")
                result = pipe.until("Filtering")
                while not result["blocked"]:
                    result = pipe.until("Filtering")
                self.assertEqual(result["recent"][0]["host"], "ads.doubleclick.net")
                print(
                    "START",
                    i,
                    "gate",
                    round((prepared - connected) * 1000, 1),
                    "request",
                    round((self.site.requests[0][2] - self.start) * 1000, 1),
                    flush=True,
                )

    @unittest.skipUnless(os.getenv("MELLOW_GECKO_DOCUMENTS"), "document timing run")
    def test_document_holds(self):
        # The helper dumps one "Mellow document ms" sample per navigation.
        data = (ROOT / "target/default.rules").read_bytes()
        self.base = hashlib.sha256(data).hexdigest()
        (self.home / (self.base + ".rules")).write_bytes(data)
        with self.run_gecko() as pipe:
            pipe.send(self.rules())
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            count = int(os.environ["MELLOW_GECKO_DOCUMENTS"])
            for i in range(count):
                host = "127.0.0.1" if i < count // 2 else "example.org"
                if i % 10 == 0:
                    print("LOAD", i, host, os.getloadavg(), flush=True)
                url = f"http://{host}:{self.site.server_port}/measure/{i}"
                if i == 0:
                    pipe.open(url)
                else:
                    pipe.send({"Send": {"id": 1, "command": {"Web": {"Load": url}}}})
                self.assertEqual(pipe.until("Address")["url"], url)
                self.wait(f"/done/measure/{i}")
                time.sleep(0.025)

    def test_stop(self):
        rules = self.rules()
        with self.run_gecko() as pipe:
            pipe.send(rules)
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.open(self.url)
            self.wait("/done/")
            self.assertEqual(pipe.until("Address")["url"], self.url)
            url = self.url.replace("/page", "/stop-here")

            def navigate(action):
                pipe.send({"Send": {"id": 1, "command": {"Web": {action: url}}}})

            navigate("Load")
            self.assertEqual(
                pipe.until("Stopped", forbidden=("Address", "Failure"))["url"], url
            )
            self.assertFalse(
                any(path == "/stop-here" for path, *_ in self.site.requests)
            )
            # A policy acknowledgement is a barrier for pending messages.
            pipe.send(self.rules(2))
            self.assertEqual(
                pipe.until("RulesApplied", forbidden=("Address", "Failure")), 2
            )
            navigate("OpenStopped")
            self.wait("/stop-here")
            self.assertEqual(pipe.until("Address")["url"], url)
            navigate("Load")
            self.assertEqual(
                pipe.until("Stopped", forbidden=("Address", "Failure"))["url"], url
            )
            self.assertEqual(sum(p == "/stop-here" for p, *_ in self.site.requests), 1)

    def test_space_keys(self):
        def rules(space, generation, off=False):
            update = self.rules(generation, off)["Rules"]
            return {"RulesFor": {"space": space, "update": update}}

        with self.run_gecko() as pipe:
            pipe.send(self.rules(100))
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.send(rules(10, 4))
            pipe.send(rules(20, 1, off=True))
            pipe.open(self.url, 1, 10)
            self.assertEqual(pipe.until("RulesApplied"), 4)
            self.wait("/done/true/none/false")
            pipe.open(self.url, 2, 20)
            self.assertEqual(pipe.until("RulesApplied", view=2), 1)
            self.wait("/done/false/block/false")
            self.assertEqual(sum(p == "/blocked.js" for p, *_ in self.site.requests), 1)
            pipe.send(rules(10, 5, off=True))
            self.assertEqual(pipe.until("RulesApplied"), 5)
            pipe.send(rules(20, 2))
            self.assertEqual(pipe.until("RulesApplied", view=2), 2)
            self.site.requests.clear()
            for view, expected in [(2, "true/none"), (1, "false/block")]:
                pipe.send(
                    {
                        "Send": {
                            "id": view,
                            "command": {"Web": {"Reload": {"fresh": True}}},
                        }
                    }
                )
                self.wait("/done/" + expected)
            self.assertEqual(sum(p == "/blocked.js" for p, *_ in self.site.requests), 1)
            pipe.send({"DropSpace": 10})
            pipe.until("Closed")
            pipe.send(rules(10, 6))
            for view, key in [(3, 10), (4, 99)]:
                pipe.open(self.url + "?forbidden", view, key)
                self.assertEqual(pipe.until("Failure", view=view)["code"], 226)
                pipe.until("Closed", view=view)
            invalid = rules(20, 3)
            invalid["RulesFor"]["update"]["base"] = "a" * 64
            pipe.send(invalid)
            self.assertEqual(pipe.until("Failure", view=2)["code"], 226)
            pipe.until("Closed", view=2)
            self.assertFalse(any("forbidden" in p for p, *_ in self.site.requests))

    def workers(self, pipe, name, filtered, view=1, space=None):
        pipe.open(self.url.replace("/page", "/workers/" + name), view, space)
        for kind in ("service", "shared"):
            self.wait(f"/worker-control/{kind}/{name}")
            requested = [p for p, *_ in self.site.requests]
            ad = f"/worker-ad/{kind}/{name}"
            self.assertEqual(ad not in requested, filtered, requested)
        self.wait(f"/done/service/{name}/registered")

    def test_workers(self):
        with self.run_gecko() as pipe:
            pipe.send(self.rules())
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            self.workers(pipe, "single", True)

    def test_space_workers(self):
        # Requests from these workers have no tab. They belong to the profile,
        # so every Space with an open view filters them.
        def rules(space, generation, off=False):
            update = self.rules(generation, off)["Rules"]
            return {"RulesFor": {"space": space, "update": update}}

        with self.run_gecko() as pipe:
            pipe.send(self.rules(100))
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.send(rules(10, 1))
            pipe.send(rules(20, 1, off=True))
            # An installed Space without a view must not filter this one.
            self.workers(pipe, "off", False, 1, 20)
            self.workers(pipe, "filtered", True, 2, 10)
            self.workers(pipe, "strict", True, 3, 20)
            pipe.send({"DropSpace": 10})
            pipe.until("Closed", view=2)
            self.workers(pipe, "closed", False, 4, 20)

    def test_cross_origin_replacements(self):
        with self.run_gecko() as pipe:
            pipe.send(self.rules())
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.open(self.url.replace("/page", "/cross"))
            self.wait("/done/cross/")
            paths = [path for path, *_ in self.site.requests]
            self.assertFalse(any(path.startswith("/cross-") for path in paths), paths)
            self.assertIn("/done/cross/111111/6/true", paths)

    def test_query_document_start(self):
        rules = self.rules()
        with self.run_gecko() as pipe:
            pipe.send(rules)
            pipe.send({"Prepare": 1})
            pipe.until("Prepare")
            pipe.open(self.url + "?document=first*page#details")
            self.wait("/done/true/none/false")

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
            pipe.send(
                {"Send": {"id": 1, "command": {"Web": {"Reload": {"fresh": True}}}}}
            )
            self.wait("/done/false/block/false")
            self.wait("/blocked.js")
        for file in self.home.rglob("*"):
            if file.is_file():
                self.assertNotIn(MARK.encode(), file.read_bytes(), str(file))

    @unittest.skipUnless(PRIOR.exists(), "stage previous release")
    def test_upgrade(self):
        old = self.profile / "extensions/uBlock0@raymondhill.net.xpi"
        with self.run_gecko(PRIOR) as pipe:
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
