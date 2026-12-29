import runpy
import unittest
from pathlib import Path

SCRIPT = runpy.run_path(str(Path(__file__).parents[1] / "test-startup-dns.py"))
question = SCRIPT["question"]
unexpected = SCRIPT["unexpected"]
HEADER = b"\x12\x34\x01\x00\0\1" + bytes(6)
NAME = b"\x03ADS\x07Mozilla\x03Org\0"
AAAA = b"\0\x1c\0\1"


class StartupDNS(unittest.TestCase):
    def test_echoes_only_the_original_question(self):
        opt = b"\0\0\x29\4\0" + bytes(6)
        name, answer = question(HEADER[:-1] + b"\1" + NAME + AAAA + opt)
        self.assertEqual(name, "ads.mozilla.org")
        self.assertEqual(answer, b"\x12\x34\x81\x83\0\1" + bytes(6) + NAME + AAAA)
        self.assertIsNone(question(answer))

    def test_ignores_truncated_or_compressed_names(self):
        valid = HEADER + NAME + AAAA
        for end in range(len(valid)):
            self.assertIsNone(question(valid[:end]))
        for bad in [
            b"\xc0\x0c",
            b"\x01\xff\0",
            b"\x40" + b"a" * 64 + b"\0",
            b"\x01\n\0",
        ]:
            self.assertIsNone(question(HEADER + bad + AAAA))

    def test_rejects_promotional_names_on_domain_boundaries(self):
        unwanted = {
            "ads.mozilla.org",
            "us.location.services.mozilla.com",
            "services.addons.mozilla.org",
        }
        allowed = {
            "firefox.settings.services.mozilla.com",
            "ublockorigin.github.io",
            "notads.mozilla.org",
            "ads.mozilla.org.test",
        }
        self.assertEqual(unexpected(allowed | unwanted), unwanted)
