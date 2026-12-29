import io
import runpy
import tempfile
import unittest
from contextlib import redirect_stdout
from http.client import HTTPConnection
from pathlib import Path
from queue import Queue
from unittest.mock import patch
from urllib.parse import urlsplit

video = runpy.run_path(str(Path(__file__).resolve().parents[1] / "video_test.py"))


def encode(number):
    bits = [1, 0] + [(number >> i) & 1 for i in range(12)] + [0, 1]
    return [bytes([234 if bit else 15]) * 3 for bit in bits]


class VideoTest(unittest.TestCase):
    def test_cells(self):
        read = video["frame_number"]
        for n in (0, 1, 3, 10, 128, 4095):
            self.assertEqual(read(encode(n)), n)
        sample = encode(40)
        self.assertIsNone(read(sample[:-1]))
        for side in (0, 1, -2, -1):
            broken = sample.copy()
            broken[side] = bytes([255 - v for v in sample[side]])
            self.assertIsNone(read(broken))
        sample[5] = bytes([244, 205, 56])
        self.assertIsNone(read(sample))
        self.assertEqual(video["sample_points"](1920)[0], 600)
        self.assertEqual(video["sample_points"](960)[-1], 660)

    def test_ranges(self):
        extent = video["byte_range"]
        self.assertIsNone(extent("bytes=-2", 0))
        for header, result in [
            (None, (0, 10)),
            ("bytes=-2", (8, 10)),
            ("bytes=-15", (0, 10)),
            ("bytes=4-", (4, 10)),
            ("bytes=2-999", (2, 10)),
            ("bytes=0-0", (0, 1)),
            ("bytes=2-1", None),
            ("bytes=-0", None),
            ("bytes=10-", None),
            ("bytes=-", None),
            ("bytes=1-2,4-5", None),
            ("bytes=" + "1" * 300 + "-", None),
        ]:
            with self.subTest(header=header):
                self.assertEqual(extent(header, 10), result)

    def test_server(self):
        site = video["site"]

        def render(path, *_):
            path.write_bytes(b"0123456789")

        with (
            tempfile.TemporaryDirectory() as folder,
            patch.dict(video["render"].__globals__, render=render),
            site(folder, 30, 8, "Chromium") as (url, reports),
        ):
            conn = HTTPConnection(urlsplit(url).netloc, timeout=3)
            try:

                def request(method, path, **headers):
                    conn.request(method, path, headers=headers)
                    reply = conn.getresponse()
                    return reply.status, reply.read(), reply.headers

                for method, expected in [("HEAD", b""), ("GET", b"234")]:
                    status, data, headers = request(
                        method, "/test.webm", Range="bytes=2-4"
                    )
                    self.assertEqual((status, data), (206, expected))
                    self.assertEqual(headers["Content-Length"], "3")
                    self.assertEqual(headers["Content-Range"], "bytes 2-4/10")
                self.assertEqual(
                    request("GET", "/test.webm", Range="bytes=12-")[0], 416
                )
                self.assertEqual(request("GET", "/", Host="elsewhere.invalid")[0], 403)
                self.assertEqual(request("GET", "/missing")[0], 404)
                event = "/start/1010/32/0/29/1920/1080"
                request("HEAD", event)
                self.assertTrue(reports.empty())
                for agent, label in [
                    ("AppleWebKit/1 Chrome/1", "start"),
                    ("Firefox/1", "wrong engine"),
                ]:
                    request("GET", event, **{"User-Agent": agent})
                    self.assertEqual(reports.get(timeout=1)[0], label)
            finally:
                conn.close()

    def test_delivery(self):
        initial = (1000, 30, 0, 30, 1920, 1080)
        final = (9000, 270, 0, 270, 1920, 1080)
        samples = [(i / 30, i + 30) for i in range(240)]

        def check(values, end=final, rejected=0):
            with redirect_stdout(io.StringIO()):
                video["validate"](initial, end, values, rejected, 8, 8, 30)

        check(samples)
        # Player reports look healthy even when the displayed picture freezes.
        for broken in [
            [],
            samples[:1],
            samples[:10] + samples[36:],
            [(t, n - 25) for t, n in samples],
            [(t, int(n * 0.6)) for t, n in samples],
            [*samples[:150], (5, 95), *samples[151:]],
        ]:
            with self.assertRaises(RuntimeError):
                check(broken)
        with self.assertRaises(RuntimeError):
            check(samples, rejected=3)
        with self.assertRaises(RuntimeError):
            check(samples, end=initial)
        with self.assertRaises(RuntimeError):
            check(samples, end=(*final[:4], 1920, 720))
        with self.assertRaisesRegex(RuntimeError, "start"):
            video["receive"](Queue(), "start", timeout=0)
