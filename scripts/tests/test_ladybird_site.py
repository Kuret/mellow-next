import io
import os
import runpy
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from zipfile import ZipFile

driver = runpy.run_path(str(Path(__file__).resolve().parents[1] / "ladybird_site.py"))
snapshot = driver["snapshot"]


class Socket:
    def __init__(self, request):
        self.request = io.BytesIO(request)
        self.response = io.BytesIO()

    def makefile(self, mode, buffering):
        return self.request

    def sendall(self, data):
        self.response.write(data)


class Samples(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.site = Path(work.name) / "dist"
        self.site.mkdir()
        (self.site / "index.html").write_bytes(b"<title>Lake trail</title>")
        (self.site / "views").mkdir()
        (self.site / "views" / "sample tile.svg").write_bytes(b"<svg/>")
        self.stream = io.BytesIO()

    def request(
        self,
        path,
        status=200,
        method="GET",
        host="127.0.0.1:8123",
        spa=False,
        accept="text/html, image/png, */*;q=0.1",
        extra="",
    ):
        sock = Socket(
            f"{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: {accept}\r\n{extra}\r\n".encode()
        )
        with ZipFile(self.stream) as archive:
            server = SimpleNamespace(
                archive=archive,
                items={item.filename: item for item in archive.infolist()},
                server_port=8123,
                spa=spa,
            )
            driver["Handler"](sock, ("127.0.0.1", 42), server)
        headers, body = sock.response.getvalue().split(b"\r\n\r\n", 1)
        self.assertIn(f" {status} ".encode(), headers.splitlines()[0])
        return headers, body

    def test_assets_are_a_snapshot(self):
        snapshot(self.site, self.stream)
        (self.site / "index.html").write_bytes(b"edited")
        (self.site / "later.html").write_bytes(b"new")
        headers, body = self.request("/case/compare")
        self.assertIn(b"Content-Security-Policy: default-src 'self'", headers)
        self.assertIn(b"form-action 'none'", headers)
        self.assertEqual(body, b"<title>Lake trail</title>")
        self.request("/later.html", 404)
        for prefix in ["/case/", "/"]:
            path = prefix + "views/sample%20tile.svg?v=3"
            headers, body = self.request(path)
            self.assertIn(b"Content-Type: image/svg+xml", headers)
            self.assertEqual(body, b"<svg/>")
            headers, body = self.request(path, method="HEAD")
            self.assertIn(b"Content-Length: 6", headers)
            self.assertEqual(body, b"")

    def test_query_cannot_name_another_file(self):
        snapshot(self.site, self.stream)
        for path in [
            "/views/",
            "/hidden/%FF.html",
            "/sub//index.html",
            "/case/../index.html",
            "/%2e./index.html",
            "/case/..%2findex.html",
            "/case/%5cindex.html",
            "/index%00.html",
            "http://127.0.0.1:8123/index.html",
            "/case/not-found?index.html",
        ]:
            with self.subTest(path=path):
                self.request(path, 404)
        for host in ["other.test", "127.0.0.1:8124", "127.0.0.1:8123\r\nHost: other"]:
            self.request("/case/compare", 404, host=host)
        self.request("/case/compare", 501, method="POST")

    def test_indexes_in_the_site_are_still_snapshots(self):
        (self.site / "views" / "index.html").write_bytes(b"second")
        snapshot(self.site, self.stream)
        (self.site / "views" / "index.html").unlink()
        for spa in (True, False):
            self.assertIn(b"Lake trail", self.request("/", spa=spa)[1])
            for path in ("/views/", "/case/views/?walk=1", "/views/index.html"):
                self.assertEqual(self.request(path, spa=spa)[1], b"second")

    def test_single_page_app_mode_opens_at_root_and_falls_back_only_for_pages(self):
        snapshot(self.site, self.stream)
        headers, body = self.request("/case/compare", 302, spa=True)
        self.assertIn(b"Location: /\r\n", headers)
        self.assertEqual(body, b"")
        for path in ("/walks/ridge?ref=view", "/user/one/", "/tr%C3%A8s"):
            self.request(path, 404)
            self.assertIn(b"Lake trail", self.request(path, spa=True)[1])
            headers, body = self.request(path, spa=True, method="HEAD")
            self.assertIn(b"Content-Type: text/html", headers)
            self.assertEqual(body, b"")
        self.request("/walks/ridge", 501, spa=True, method="POST")
        for path in (
            "/missing.png",
            "/missing.js?as=route",
            "/.hidden",
            "/../views",
            "/case/%2e%2e/foo",
            "/%00",
            "/%F1",
            "/.secret/new/",
            "/missing.json/",
        ):
            with self.subTest(path=path):
                self.request(path, 404, spa=True)
        for accept in ("*/*", "text/html;q=0", "application/json"):
            self.request("/api", 404, spa=True, accept=accept)
        for extra in ("Sec-Fetch-Mode: cors\r\n", "Sec-Fetch-Dest: script\r\n"):
            self.request("/api", 404, spa=True, extra=extra)
        self.request("/case/compare", 404, spa=True, host="other.test")
        self.request("/missing", 404, spa=True, host="127.0.0.1:8123\r\nHost: other")

    def test_rejects_non_assets_before_starting_the_browser(self):
        for name in (".env", "private.key", "source.rs", "hidden\n.css", ".git"):
            with self.subTest(name=name):
                path = self.site / name
                if name == ".git":
                    path.mkdir()
                else:
                    path.touch()
                with self.assertRaises(ValueError):
                    snapshot(self.site, self.stream)
                if path.is_dir():
                    path.rmdir()
                else:
                    path.unlink()
        (self.site / "index.html").unlink()
        with self.assertRaisesRegex(ValueError, "index.html"):
            snapshot(self.site, self.stream)

    @unittest.skipUnless(os.name == "posix", "Linux lab")
    def test_refuses_links_and_special_files(self):
        secret = self.site.parent / "elsewhere.html"
        secret.write_bytes(b"do not copy")
        link = self.site / "site.html"
        for create in (
            lambda: link.symlink_to(secret),
            lambda: link.symlink_to(self.site.parent, target_is_directory=True),
            lambda: link.hardlink_to(secret),
            lambda: os.mkfifo(link),
        ):
            create()
            with self.assertRaisesRegex(ValueError, "Unsupported"):
                snapshot(self.site, self.stream)
            link.unlink()
        link = self.site.parent / "shortcut"
        link.symlink_to(self.site, target_is_directory=True)
        with self.assertRaises(ValueError):
            snapshot(link, self.stream)

    def test_oversize_uploads_have_distinct_file_and_total_limits(self):
        with patch.dict(snapshot.__globals__, LIMIT=32):
            (self.site / "item.png").write_bytes(b"x" * 33)
            with self.assertRaises(ValueError):
                snapshot(self.site, self.stream)
            (self.site / "item.png").unlink()
            for n in range(4):
                (self.site / f"item{n}.png").write_bytes(b"x" * 32)
            with self.assertRaises(ValueError):
                snapshot(self.site, self.stream)

    def test_cannot_replace_the_site_with_a_capture(self):
        output = self.site / "image.png"
        output.write_bytes(b"existing")
        with self.assertRaisesRegex(ValueError, "new PNG"):
            driver["run"](SimpleNamespace(save=output), [])
        self.assertEqual(output.read_bytes(), b"existing")

    def test_site_zoom_limits_apply_before_the_launcher_runs(self):
        for percent in [49, 50, 100, 125, 200, 201]:
            argv = ["--site", str(self.site), "--zoom", str(percent), "--", "bwrap"]
            main = driver["main"]
            with patch.dict(main.__globals__, run=lambda args, cmd: args.zoom):
                if 50 <= percent <= 200:
                    self.assertEqual(main(argv), percent)
                else:
                    with (
                        patch("sys.stderr", io.StringIO()),
                        self.assertRaises(SystemExit),
                    ):
                        main(argv)

    def test_site_arguments_cannot_add_another_launcher(self):
        main = driver["main"]
        with (
            patch.dict(main.__globals__, run=lambda *_: self.fail()),
            patch("sys.stderr", io.StringIO()),
            self.assertRaises(SystemExit),
        ):
            main(["--site", str(self.site), "--", "bwrap", "--", "bwrap"])

    def test_nested_display_never_guesses_a_host_socket(self):
        with (
            patch.dict(os.environ, {}, clear=True),
            self.assertRaisesRegex(ValueError, "Wayland"),
        ):
            driver["parent_socket"]()

    def test_only_the_requested_engines_and_bounded_steps_reach_the_app(self):
        main = driver["main"]
        capture = [
            "--site",
            str(self.site),
            "--save",
            "check.png",
            "--engines",
            "Gecko",
            "Ladybird",
        ]
        steps = [
            "zoom 125",
            "lead Gecko",
            "hover 4 5",
            "click 12 300",
            "key BackTab",
            "drag 1 5 24 99",
            "scroll 1 5 -720",
            "wait 200",
            "differences exact",
        ]

        def args(steps):
            return [arg for step in steps for arg in ("--step", *step.split(" "))]

        with patch.dict(main.__globals__, run=lambda args, cmd: args.step):
            self.assertEqual(main([*capture, *args(steps), "--", "bwrap"]), steps)
            for bad in [
                ["lead Chromium"],
                ["differences", "click 125 40"],
                ["differences raw"],
                ["differences", "differences"],
                ["key Enter"],
                ["key Ctrl+C"],
                ["key V"],
                ["wait 0"],
                ["zoom 201"],
                ["zoom 49"],
                ["scroll 1 2 -721"],
                ["scroll 1 2 0"],
                ["click -0 1"],
                ["hover 1 6\nz"],
                ["click 0 65536"],
                ["click 1 ２"],
                ["lead Gecko;"],
                ["drag 4 5 6"],
                ["wait 5000"] * 4,
                ["key Left"] * 33,
                ["wait 20\nclick 1 5"],
                ["hover 1 2", "type hello"],
            ]:
                with (
                    self.subTest(bad=bad),
                    patch("sys.stderr", io.StringIO()),
                    self.assertRaises(SystemExit),
                ):
                    main([*capture, *args(bad), "--", "bwrap"])
            with patch("sys.stderr", io.StringIO()), self.assertRaises(SystemExit):
                main(["--site", str(self.site), "--step", "key", "Up", "--", "bwrap"])

    def test_pixel_counts_are_bounded_and_cover_each_follower_once(self):
        parse = driver["difference_report"]
        engines = ("Ladybird", "Gecko", "Chromium")
        prefix = b"MELLOW_SAMPLE differences 3 Gecko "
        self.assertEqual(
            parse(prefix + b"Chromium 2 45 Ladybird 0 42\n", 3, engines),
            ["Chromium vs Gecko · 2 of 45 pixels differ", "Ladybird vs Gecko · 0 of 42 pixels differ"],
        )
        self.assertIsNone(parse(prefix + b"Chromium 2 45 Ladybird 0 42\n", 2, engines))
        for bad in [
            b"Chromium 2 45", b"Chromium 2 45 Chromium 0 42",
            b"WebKit 2 45 Ladybird 0 42", b"Gecko 2 45 Ladybird 0 42",
            b"Chromium 2 45 Ladybird 0 0", b"Chromium 12 10 Ladybird 0 42",
            b"Chromium 2 10485761 Ladybird 0 42", b"Chromium 2 45 Ladybird 0 42 private",
            b"Chromium 2 45 Ladybird 0 42\r", b"Chromium 2 45 Ladybird 0 42\nextra",
        ]:
            with self.subTest(bad=bad):
                self.assertIsNone(parse(prefix + bad + b"\n", 3, engines))

    def test_wait_for_the_whole_run_and_only_report_known_reasons(self):
        status = driver["sample_status"]
        self.assertEqual(status(b"MELLOW_SAMPLE ready\n", 0), "")
        self.assertEqual(status(b"MELLOW_SAMPLE complete 2\n", 2), "")
        for line in [
            b"MELLOW_SAMPLE ready\n",
            b"MELLOW_SAMPLE loading\n",
            b"MELLOW_SAMPLE progress 2\n",
            b"MELLOW_SAMPLE complete 1\n",
            b"MELLOW_SAMPLE complete 3\n",
            b"MELLOW_SAMPLE stopped 1 Secret Control\n",
            b"MELLOW_SAMPLE stopped 1 Gecko Unknown\n",
            b"MELLOW_SAMPLE stopped 1 Gecko Layout private\n",
            b"MELLOW_SAMPLE stopped 3 Gecko Layout\n",
        ]:
            with self.subTest(line=line):
                self.assertIsNone(status(line, 2))
        self.assertIn(
            "step 2 in Ladybird",
            status(b"MELLOW_SAMPLE stopped 2 Ladybird Sensitive\n", 2),
        )
        with self.assertRaises(RuntimeError):
            status(b"MELLOW_SAMPLE failed\n", 2)
