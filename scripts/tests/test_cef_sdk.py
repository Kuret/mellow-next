import copy
import hashlib
import io
import json
import re
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import cef_sdk

INDEX = Path(__file__).parent / "fixtures/engine-updates/cef-index.json"


class CefPins(unittest.TestCase):
    def test_the_crate_and_the_downloads_are_one_build(self):
        manifest = (cef_sdk.HELPER / "Cargo.toml").read_text()
        [crate] = re.findall(r'(?m)^cef = \{ version = "=([0-9.]+)"', manifest)
        pins = cef_sdk.pins()
        build = cef_sdk.crate_build(crate, (cef_sdk.HELPER / "Cargo.lock").read_text())
        self.assertEqual(pins["version"].split("+")[0], build)
        for platform, kind in cef_sdk.ARCHIVES.items():
            name = f"{cef_sdk.SITE}cef_binary_{pins['version']}_{platform}_{kind}.tar."
            # Builds since December 2026 use xz.
            self.assertIn(
                pins[platform]["url"], [name.replace("+", "%2B") + kind for kind in ("bz2", "xz")]
            )
            self.assertRegex(pins[platform]["sha256"], r"\A[0-9a-f]{64}\Z")
        self.assertEqual(
            pins["windows64"]["files"].keys(), {*cef_sdk.WINDOWS, cef_sdk.LOCALES}
        )

    def test_a_lock_file_for_another_crate_stops_the_change(self):
        lock = 'name = "cef"\nversion = "158.1.1+158.0.7"\n'
        self.assertEqual(cef_sdk.crate_build("158.1.1", lock), "158.0.7")
        for text in (lock.replace("158.1.1", "158.1.0"), lock + lock, ""):
            with self.assertRaisesRegex(ValueError, "Cargo.lock"):
                cef_sdk.crate_build("158.1.1", text)

    def index(self):
        index = json.loads(INDEX.read_text())
        for platform in cef_sdk.PLATFORMS:
            for item in index[platform]["versions"]:
                item["files"] = [
                    {"type": kind, "name": f"{platform}-{kind}", "sha1": kind}
                    for kind in ("minimal", "client", "standard")
                ]
        return index

    def test_only_a_stable_build_for_every_platform_is_chosen(self):
        index = self.index()
        build, files = cef_sdk.choose(index, "158.0.7")
        self.assertEqual(build, "158.0.7+g8900448+chromium-158.0.8127.108")
        self.assertEqual(files["linux64"]["name"], "linux64-client")
        self.assertEqual(files["windows64"]["name"], "windows64-minimal")
        with self.assertRaisesRegex(ValueError, "stable"):
            cef_sdk.choose(index, "160.1.0")
        for platform in cef_sdk.PLATFORMS:
            other = copy.deepcopy(index)
            other[platform]["versions"] = [
                item for item in other[platform]["versions"]
                if not item["cef_version"].startswith("158.0.7+")
            ]
            with self.subTest(platform), self.assertRaisesRegex(ValueError, platform):
                cef_sdk.choose(other, "158.0.7")

    def test_a_chromium_that_drops_site_data_is_refused(self):
        dom = """BASE_FEATURE_ENUM_PARAM(DomStorageSqliteRolloutStage,
            kDomStorageSqliteNewDatabasesStage, &kDomStorageSqliteNewDatabases,
            DomStorageSqliteRolloutStage::%s, &kStages);"""
        database = """BASE_FEATURE_ENUM_PARAM(SqliteRolloutStage,
            kIdbSqliteOnDiskRolloutStage, &features::kIdbSqliteOnDiskRollout,
            "stage",
            SqliteRolloutStage::%s, &kStages);"""

        def check(storage, indexed):
            sources = {"features.cc": dom % storage, "bucket_context.cc": database % indexed}
            cef_sdk.check_storage("1.2.3.4", lambda _, path: sources[path.rsplit("/", 1)[1]])

        check("kUseLevelDbForNewDatabases", "kUseLevelDbForNewStores")
        check("kUseSqliteForNewDatabases", "kUseSqliteForNewStores")
        for storage, indexed in (
            ("kUseSqliteOnly", "kUseSqliteForNewStores"),
            ("kUseLevelDbForNewDatabases", "kUseLevelDbOnly"),
            ("kUseLevelDbForNewDatabases", "kMigrateDataToSqliteGentle"),
        ):
            with self.subTest(storage + indexed), self.assertRaisesRegex(ValueError, "may drop"):
                check(storage, indexed)
        # The setting is no longer where we look for it.
        with self.assertRaisesRegex(ValueError, "may drop"):
            cef_sdk.check_storage("1.2.3.4", lambda *_: "")

    def archive(self, skip=""):
        files = {original: name.encode() for name, original in cef_sdk.WINDOWS.items()}
        files["Resources/locales/en-US.pak"] = b"english"
        files["Resources/locales/nl.pak"] = b"dutch"
        files["Release/libcef.lib"] = b"not shipped"
        files["include/cef_version.h"] = (
            b'#define CEF_COMMIT_NUMBER 3749\n#define CEF_SANDBOX_COMPAT_HASH "289b33a8be8a12a3"\n'
        )
        files.pop(skip, None)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        path = Path(folder.name) / "sdk.tar.bz2"
        with tarfile.open(path, "w:bz2") as archive:
            for name, body in files.items():
                item = tarfile.TarInfo("cef_binary/" + name)
                item.size = len(body)
                archive.addfile(item, io.BytesIO(body))
        return path

    def test_windows_pins_cover_every_file_we_ship(self):
        pins = cef_sdk.windows_files(self.archive())
        self.assertEqual((pins["commit"], pins["sandbox"]), (3749, "289b33a8be8a12a3"))
        self.assertEqual(pins["files"].keys(), {*cef_sdk.WINDOWS, cef_sdk.LOCALES})
        # The sandbox bootstrap starts our helper, so it has the helper's name.
        self.assertEqual(
            pins["files"]["mellowcef.exe"], hashlib.sha256(b"mellowcef.exe").hexdigest()
        )
        for missing in ("Release/libcef.dll", "include/cef_version.h"):
            with self.subTest(missing), self.assertRaisesRegex(ValueError, "has no"):
                cef_sdk.windows_files(self.archive(skip=missing))


if __name__ == "__main__":
    unittest.main()
