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

    def request(self, path, status=200, method="GET", host="127.0.0.1:8123"):
        sock = Socket(f"{method} {path} HTTP/1.1\r\nHost: {host}\r\n\r\n".encode())
        with ZipFile(self.stream) as archive:
            server = SimpleNamespace(
                archive=archive,
                items={item.filename: item for item in archive.infolist()},
                server_port=8123,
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
            "/",
            "/views/",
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
