import hashlib
import io
import runpy
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import cef_fixture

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


LINUX = cef_fixture.linux(vars(signing["release_linux"]))
WINDOWS, WINDOWS_PINS = cef_fixture.windows(signing["release_windows"].PACKAGE)


class BrowserArchive(unittest.TestCase):
    blocker = cef_fixture.gecko_archive()

    def setUp(self):
        # This host can have a real build of the blocker.
        self.enterContext(patch.object(signing["release_gecko"], "WASM", Path("/nonexistent")))

    def examine(
        self, additional=(), content=None, *, include_blocker=True, stable_root=None, skip=""
    ):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / "Mellow-Next-Linux-x64.tar.gz"
            with tarfile.open(package, "w:gz") as archive:
                for name in (
                    "Mellow-Next",
                    *(name for name in LINUX if name != skip),
                    "gecko/firefox",
                    *(["gecko/browser/omni.ja"] if include_blocker else []),
                    *additional,
                ):
                    item = tarfile.TarInfo(f"Mellow-Next/{name}")
                    default = self.blocker if name == "gecko/browser/omni.ja" else b"x"
                    default = LINUX.get(name, default)
                    data = (content or {}).get(name, default)
                    item.size = len(data)
                    archive.addfile(item, io.BytesIO(data))
            check(package, "linux-x64", 1, stable_root=stable_root)

    def test_stable_linux_requires_matching_compiled_settings(self):
        root = b"public"
        for data in (b"manual", b"MellowRelease/v1/preview/1/6\npublic", b"MellowRelease/v1/stable/2/6\npublic"):
            with self.subTest(data=data), self.assertRaisesRegex(ValueError, "release root"):
                self.examine(content={"mellow-desktop": data}, stable_root=root)
        split = b"x" * (1024 * 1024 - 9) + b"MellowRelease/v1/stable/1/6\npublic"
        split += LINUX["mellow-desktop"]
        self.examine(content={"mellow-desktop": split}, stable_root=root)
        with self.assertRaisesRegex(ValueError, "Unexpected Linux package entry"):
            self.examine(
                ["./mellow-desktop"], content={"mellow-desktop": split}, stable_root=root
            )

    def test_linux_update_excludes_the_local_password_helper(self):
        with self.assertRaisesRegex(ValueError, "mellow-passwords"):
            self.examine(["mellow-passwords"])

    def test_plain_package(self):
        self.examine()

    def test_linux_requires_the_blocker_in_gecko_before_signing(self):
        with self.assertRaisesRegex(ValueError, "missing its blocker|one browser/omni.ja"):
            self.examine(include_blocker=False)
        with self.assertRaisesRegex(ValueError, "missing its blocker|one browser/omni.ja"):
            self.examine(content={"gecko/browser/omni.ja": b"not an archive"})
        for other in (
            {"hidden": False}, {"permissions": []}, {"browser_specific_settings": {}},
            {"program": b"script"},
        ):
            with self.subTest(other), self.assertRaisesRegex(ValueError, "another blocker"):
                self.examine(content={"gecko/browser/omni.ja": cef_fixture.gecko_archive(**other)})
        for name in ("mellow-ubo.xpi", "uBlock-Origin-license.txt"):
            with self.subTest(name), self.assertRaisesRegex(ValueError, "former add-on"):
                self.examine(["gecko/" + name])

    def test_gecko_has_the_blocker_that_this_host_built(self):
        with tempfile.NamedTemporaryFile() as built:
            built.write(b"\0asm another build")
            built.flush()
            with (
                patch.object(signing["release_gecko"], "WASM", Path(built.name)),
                self.assertRaisesRegex(ValueError, "another build"),
            ):
                self.examine()

    def test_zip_checks_the_blocker_in_gecko_when_gecko_ships(self):
        mac = "Mellow Next.app/Contents/"
        helper = mac + "Helpers/Mellow Gecko.app/Contents/"

        def examine(product, files):
            with tempfile.TemporaryDirectory() as tmp:
                package = Path(tmp) / signing["NAMES"][product]
                with zipfile.ZipFile(package, "w") as archive:
                    for name, data in files.items():
                        archive.writestr(name, data)
                check(package, product, 1)

        base = {mac + "MacOS/mellow-desktop": b"app"}
        package = signing["release_windows"].PACKAGE
        web = package["WEB"]
        self.enterContext(patch.dict(package["CHROMIUM"], WINDOWS_PINS))
        examine("macos-arm64", base)
        with self.assertRaisesRegex(ValueError, "mellow-passwords"):
            examine("macos-arm64", base | {mac + "MacOS/mellow-passwords": b"local"})
        with self.assertRaisesRegex(ValueError, "Gecko executable"):
            examine(
                "macos-arm64",
                base | {helper + "Resources/browser/omni.ja": self.blocker},
            )
        for product, browser, path in (
            (
                "windows-x64",
                {"mellow-desktop.exe": web, "gecko/firefox.exe": b"gecko", **WINDOWS, **cef_fixture.blocker()},
                "gecko/browser/omni.ja",
            ),
            (
                "macos-x64",
                base | {helper + "MacOS/firefox": b"gecko"},
                helper + "Resources/browser/omni.ja",
            ),
        ):
            with self.subTest(product=product):
                valid = browser | {path: self.blocker}
                examine(product, valid)
                for variant in (
                    browser,
                    browser | {path: b"old"},
                    valid | {path.upper(): b"second copy"},
                ):
                    with self.assertRaisesRegex(ValueError, "missing its blocker|one browser/omni.ja"):
                        examine(product, variant)

        windows = {
            "mellow-desktop.exe": web,
            "gecko/firefox.exe": b"gecko",
            "gecko/browser/omni.ja": self.blocker,
            **WINDOWS,
            **cef_fixture.blocker(),
        }
        for change, error in (
            ({"Mellow-Passwords.EXE": b"local"}, "mellow-passwords"),
            ({"cef-ubo/mellowcef.dll": b"patched"}, "two Chromium"),
            ({"cef/libcef.dll": b"another build"}, "minimal distribution"),
            ({"mellow-desktop.exe": b"earlier protocol"}, "Rebuild"),
            ({"blocking/ublock/library.json": b"{}"}, "blocking/ublock/library.json"),
        ):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, error):
                examine("windows-x64", windows | change)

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

    def test_linux_ships_one_complete_chromium(self):
        for name in LINUX:
            with self.subTest(missing=name), self.assertRaisesRegex(ValueError, name):
                self.examine(skip=name)
        for name in ("mellow-desktop", "cef/mellowcef", "cef/libcef.so"):
            with self.subTest(stale=name), self.assertRaisesRegex(ValueError, name):
                self.examine(content={name: b"earlier build"})
        with self.assertRaisesRegex(ValueError, "two Chromium"):
            self.examine(["cef-ubo/mellowcef"])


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
        helper=None,
    ):
        stream = io.BytesIO()
        app = "runtime/ladybird/bin/mellow-ladybird" if helper is not None else "app"
        original = helper if helper is not None else b"example"
        good = hashlib.sha256(original).hexdigest()
        data = b"different" if changed else original
        recorded = good if checksum else hashlib.sha256(data).hexdigest()
        with tarfile.open(fileobj=stream, mode="w") as archive:
            root = tarfile.TarInfo("Mellow-Ladybird")
            root.type = tarfile.DIRTYPE
            archive.addfile(root)
            for name, value in (
                (app, data),
                ("SHA256SUMS", f"{recorded}  ./{app}\n".encode()),
            ):
                entry = tarfile.TarInfo("Mellow-Ladybird/" + name)
                entry.size = len(value)
                archive.addfile(entry, io.BytesIO(value))
            if extra:
                entry = tarfile.TarInfo("Mellow-Ladybird/" + extra)
                entry.type = kind
                entry.mode = mode
                archive.addfile(entry)
        test_inventory = hashlib.sha256(f"SHA256SUMS\0{app}\0".encode()).hexdigest()
        lab.check_stream(
            io.BytesIO(stream.getvalue() + tail), {test_inventory}, {app: good}
        )

    def test_lab_needs_the_current_comparison_script_even_when_checksums_match(self):
        compare = lab.ROOT / "crates/compare/src"
        target = b";\n".join(
            (compare / name).read_bytes() for name in ("words.json", "target.js")
        )
        prefix = b"\0" * (256 * 1024 - 20)
        self.examine(helper=prefix + target + b"\0tail")
        with self.assertRaisesRegex(ValueError, "ladybird-lab.sh --snapshot"):
            self.examine(helper=prefix + target[:-24] + b"old version\0")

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
