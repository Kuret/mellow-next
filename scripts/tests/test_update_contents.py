import hashlib
import io
import runpy
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
signing = runpy.run_path(str(SCRIPTS / "update-repository.py"))
check = signing["check_contents"]
lab = signing["release_ladybird"]


class RelayArchive(unittest.TestCase):
    def examine(self, *, extra=None, skip="", mode=0o700, empty=False):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / signing["NAMES"]["relay-linux-x64"]
            with tarfile.open(package, "w:gz") as archive:
                for name in ("mellow-sync", "mellow-relay", "mellow-rescue",
                             "mellow-relay-update", "PERSONAL-SYNC.md"):
                    if name == skip:
                        continue
                    item = tarfile.TarInfo(f"Mellow-Next-Relay/{name}")
                    item.mode = 0o600 if name.endswith(".md") else mode
                    item.size = int(not empty)
                    archive.addfile(item, io.BytesIO(b"x"))
                if extra:
                    archive.addfile(extra)
            check(package, "relay-linux-x64", 1)

    def test_only_the_five_private_release_files_are_accepted(self):
        self.examine()
        folder = tarfile.TarInfo("profile")
        folder.type = tarfile.DIRTYPE
        for kwargs in (
            {"extra": folder},
            {"extra": tarfile.TarInfo("Mellow-Next-Relay/session.key")},
            {"extra": tarfile.TarInfo("Mellow-Next-Relay/mellow-sync")},
            {"skip": "mellow-relay-update"},
            {"mode": 0o600},
            {"mode": 0o777},
            {"empty": True},
        ):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                self.examine(**kwargs)


class BrowserArchive(unittest.TestCase):
    def examine(self, additional=(), content=None):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / "Mellow-Next-Linux-x64.tar.gz"
            with tarfile.open(package, "w:gz") as archive:
                for name in (
                    "Mellow-Next",
                    "mellow-desktop",
                    "cef/mellowcef",
                    "gecko/firefox",
                    *additional,
                ):
                    item = tarfile.TarInfo(f"Mellow-Next/{name}")
                    data = (content or {}).get(name, b"x")
                    item.size = len(data)
                    archive.addfile(item, io.BytesIO(data))
            check(package, "linux-x64", 1)

    def test_plain_package(self):
        self.examine()

    def test_gecko_audio_requires_matching_credits_and_binary(self):
        gecko = signing["release_gecko"]
        library = b"Linux Gecko build"
        bundle = {
            gecko.LIBRARY: library,
            gecko.STAMP: f"{hashlib.sha256(library).hexdigest()}\n".encode(),
            gecko.PATCH: gecko.SOURCE.read_bytes(),
            gecko.LICENSE: b"cubeb license",
        }
        self.examine(bundle, bundle)
        self.examine([gecko.LIBRARY])
        for item in bundle:
            with (
                self.subTest(missing=item),
                self.assertRaisesRegex(ValueError, "Gecko"),
            ):
                self.examine(bundle.keys() - {item}, bundle)
            with self.subTest(empty=item), self.assertRaisesRegex(ValueError, "Gecko"):
                self.examine(bundle, bundle | {item: b""})
        with self.assertRaisesRegex(ValueError, "Gecko"):
            self.examine(bundle, bundle | {gecko.LIBRARY: b"prior build"})

    def test_partial_blocker(self):
        with self.assertRaises(ValueError):
            self.examine(["cef-ubo/libcef.so"])

    def test_unverified_blocker(self):
        with self.assertRaises(ValueError):
            self.examine(
                [
                    f"cef-ubo/{item}"
                    for item in (
                        "mellowcef",
                        "libcef.so",
                        "resources.pak",
                        "locales/en-US.pak",
                        "NOTICE.txt",
                        "LICENSE.txt",
                        "Chromium-LICENSE.txt",
                        "CREDITS.html",
                        "mellow-ublock/LICENSE.txt",
                        "mellow-ublock/manifest.json",
                    )
                ]
            )


class LadybirdLab(unittest.TestCase):
    def examine(
        self,
        *,
        extra="",
        kind=tarfile.REGTYPE,
        mode=0o700,
        changed=False,
        checksum=False,
        tail=b"",
    ):
        stream = io.BytesIO()
        good = hashlib.sha256(b"example").hexdigest()
        data = b"different" if changed else b"example"
        recorded = good if checksum else hashlib.sha256(data).hexdigest()
        with tarfile.open(fileobj=stream, mode="w") as archive:
            root = tarfile.TarInfo("Mellow-Ladybird")
            root.type = tarfile.DIRTYPE
            archive.addfile(root)
            for name, value in (
                ("app", data),
                ("SHA256SUMS", f"{recorded}  ./app\n".encode()),
            ):
                entry = tarfile.TarInfo("Mellow-Ladybird/" + name)
                entry.size = len(value)
                archive.addfile(entry, io.BytesIO(value))
            if extra:
                entry = tarfile.TarInfo("Mellow-Ladybird/" + extra)
                entry.type = kind
                entry.mode = mode
                archive.addfile(entry)
        test_inventory = hashlib.sha256(b"SHA256SUMS\0app\0").hexdigest()
        lab.check_stream(
            io.BytesIO(stream.getvalue() + tail), {test_inventory}, {"app": good}
        )

    def test_exact_files_and_recorded_checksums(self):
        self.examine()
        for options in [
            {"extra": "runtime/profile.sqlite"},
            {"extra": "app"},
            {"extra": "../app"},
            {"extra": "file", "kind": tarfile.LNKTYPE},
            {"extra": "file", "kind": tarfile.SYMTYPE},
            {"extra": "file", "mode": 0o4700},
            {"changed": True},
            {"changed": True, "checksum": True},
            {"tail": b"another archive"},
        ]:
            with self.subTest(options=options), self.assertRaises(ValueError):
                self.examine(**options)

    def test_lab_and_browser_need_separate_repositories(self):
        verify = signing["checked_inputs"]
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            kit = folder / signing["NAMES"][lab.PRODUCT]
            desktop = folder / signing["NAMES"]["linux-x64"]
            for target in [desktop, kit]:
                target.write_bytes(b"test")
            self.assertEqual(list(verify([kit], "preview")), [(lab.PRODUCT, kit)])
            for inputs, track in [
                ([kit], "stable"),
                ([kit, desktop], "preview"),
                ([desktop, kit], "preview"),
            ]:
                with self.assertRaisesRegex(ValueError, "separate preview"):
                    list(verify(inputs, track))
