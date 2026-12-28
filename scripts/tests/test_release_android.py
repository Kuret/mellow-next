import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_android import manifest_version


class ReleaseAndroid(unittest.TestCase):
    def test_only_the_personal_package_and_an_installable_version(self):
        manifest = (
            b"package: name='app.mellownext' versionCode='42' versionName='0.1'\n"
        )
        self.assertEqual(manifest_version(manifest), 42)
        for package in (b"app.mellownext.trial.tx", b"appXmellownext", b"app.other"):
            with self.assertRaises(ValueError):
                manifest_version(manifest.replace(b"app.mellownext", package))
        for value in (b"", b"0", b"00042", b"4294967297", b"2100000001", b"42x"):
            with self.assertRaises(ValueError):
                manifest_version(manifest.replace(b"42", value))
