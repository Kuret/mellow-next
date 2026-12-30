import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_desktop import check_distribution


class ReleaseDesktop(unittest.TestCase):
    def test_build_must_contain_the_exact_settings_together(self):
        with tempfile.TemporaryDirectory() as work:
            app = Path(work) / "mellow-desktop"
            root = b'{"a":1}\n'
            for data in (
                b"",
                root,
                b"MellowRelease/v1/preview/3/8\n" + root,
                b"MellowRelease/v1/stable/33/8\n" + root,
                b"MellowRelease/v1/stable/3/9\n" + root + b" ",
                b"MellowRelease/v1/stable/3/8\n" + root[:-1] + b" " + root,
            ):
                app.write_bytes(data)
                with self.subTest(data=data), self.assertRaises(ValueError):
                    check_distribution(app, "stable", 3, root)
            app.write_bytes(b"\0MellowRelease/v1/stable/3/8\n" + root + b"\x7f")
            check_distribution(app, "stable", 3, root)
