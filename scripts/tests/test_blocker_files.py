import hashlib
import io
import json
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import blocker_files


class BlockerFiles(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        library = b"{}"
        pin = {"library_sha256": hashlib.sha256(library).hexdigest()}
        for name, body in {
            "lists/easylist.txt": b"||ads.test^",
            "lists/NOTICE.md": b"credits",
            "lists/CC-BY-SA-3.0.txt": b"CC BY-SA",
            "lists/GPL-3.0.txt": b"GPL",
            "ublock/library.json": library,
            "ublock/LICENSE.txt": b"GPL",
            "ublock/SOURCE.md": b"source",
            "ublock/pin.json": json.dumps(pin).encode(),
            "ublock/build.mjs": b"make()",
        }.items():
            path = self.root / name
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(body)

    def packaged(self):
        return {
            name: hashlib.sha256(path.read_bytes()).hexdigest()
            for name, path in blocker_files.files(self.root).items()
        }

    def test_everything_except_the_build_script_is_packaged(self):
        self.assertEqual(
            sorted(blocker_files.files(self.root)),
            [
                "blocking/lists/CC-BY-SA-3.0.txt", "blocking/lists/GPL-3.0.txt",
                "blocking/lists/NOTICE.md", "blocking/lists/easylist.txt",
                "blocking/ublock/LICENSE.txt", "blocking/ublock/SOURCE.md",
                "blocking/ublock/library.json", "blocking/ublock/pin.json",
            ],
        )

    def test_a_package_has_exactly_these_files(self):
        whole = self.packaged()
        blocker_files.check(whole, self.root)
        for name in whole:
            with self.subTest(name):
                rest = {key: value for key, value in whole.items() if key != name}
                with self.assertRaisesRegex(ValueError, f"{name} is missing"):
                    blocker_files.check(rest, self.root)
                with self.assertRaisesRegex(ValueError, name):
                    blocker_files.check(whole | {name: "0" * 64}, self.root)
        with self.assertRaisesRegex(ValueError, "extra.txt"):
            blocker_files.check(whole | {"blocking/lists/extra.txt": "0" * 64}, self.root)

    def test_a_changed_library_or_missing_licence_stops_the_build(self):
        (self.root / "ublock/library.json").write_bytes(b"{ }")
        with self.assertRaisesRegex(ValueError, "pin"):
            blocker_files.files(self.root)
        for folder, notices in blocker_files.FOLDERS.items():
            for notice in notices:
                path = self.root / folder / notice
                path.rename(self.root / "away")
                with self.subTest(notice), self.assertRaisesRegex(ValueError, notice):
                    blocker_files.files(self.root)
                (self.root / "away").rename(path)

    def test_the_android_app_has_them_as_assets(self):
        import runpy

        verify = runpy.run_path(str(blocker_files.ROOT / "scripts/windows-zip.py"))["verify_apk_blocker"]
        assets = {}
        index = []
        for name, path in sorted(blocker_files.files().items()):
            body = path.read_bytes()
            assets["assets/" + name + (".dat" if name.endswith(".gz") else "")] = body
            index.append(f"{hashlib.sha256(body).hexdigest()}  {name[9:]}\n")
        manifest = "assets/blocking/index.txt"
        assets[manifest] = "".join(index).encode()
        assets["assets/blocker/manifest.json"] = b"{}"

        def check(files):
            data = io.BytesIO()
            with zipfile.ZipFile(data, "w") as archive:
                for name, body in files.items():
                    archive.writestr(name, body)
            with zipfile.ZipFile(data) as archive:
                verify(archive)

        check(assets)
        with self.assertRaisesRegex(ValueError, "index.txt"):
            check(assets | {manifest: b"incorrect"})
        with self.assertRaisesRegex(ValueError, "index.txt"):
            check({k: v for k, v in assets.items() if k != manifest})
        compressed = next(name for name in assets if name.endswith(".gz.dat"))
        with self.assertRaisesRegex(ValueError, ".gz"):
            check(assets | {compressed: b"altered"})
        with self.assertRaisesRegex(ValueError, ".gz"):
            check(assets | {compressed[:-4]: assets[compressed]})
        with self.assertRaisesRegex(ValueError, "library.json"):
            check({k: v for k, v in assets.items() if not k.endswith("library.json")})
        with self.assertRaisesRegex(ValueError, "Gecko"):
            check({k: v for k, v in assets.items() if "/blocker/" not in k})
        with self.assertRaisesRegex(ValueError, "add-on"):
            check(assets | {"assets/ublock.xpi": b"zip"})


if __name__ == "__main__":
    unittest.main()
