import hashlib
import io
import runpy
import subprocess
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
import chromium_fixture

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


LINUX_CHROMIUM = {
    f"cef-ubo/{name}": b"x"
    for name in (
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
}
LINUX_PARTS = chromium_fixture.linux(signing["release_linux"].PACKAGE)


class BrowserArchive(unittest.TestCase):
    blocker = b"example extension"

    def setUp(self):
        self.enterContext(
            patch.object(
                signing["release_gecko"], "BLOCKER_SHA256",
                hashlib.sha256(self.blocker).hexdigest(),
            )
        )
        extension = {
            name.removeprefix("cef-ubo/mellow-ublock/"): body
            for name, body in LINUX_CHROMIUM.items() if "mellow-ublock" in name
        }
        self.enterContext(
            patch.dict(check.__globals__, BLOCKER_TREE=chromium_fixture.tree(extension))
        )

    def examine(
        self, additional=(), content=None, *, include_blocker=True, stable_root=None, skip=""
    ):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp) / "Mellow-Next-Linux-x64.tar.gz"
            with tarfile.open(package, "w:gz") as archive:
                for name in (
                    "Mellow-Next",
                    "mellow-desktop",
                    *(name for name in LINUX_CHROMIUM if name != skip),
                    "gecko/firefox",
                    *(["gecko/mellow-ubo.xpi"] if include_blocker else []),
                    *additional,
                ):
                    item = tarfile.TarInfo(f"Mellow-Next/{name}")
                    default = self.blocker if name == "gecko/mellow-ubo.xpi" else b"x"
                    default = LINUX_PARTS.get(name, default)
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
        split += LINUX_PARTS["mellow-desktop"]
        self.examine(content={"mellow-desktop": split}, stable_root=root)
        with self.assertRaisesRegex(ValueError, "Unexpected Linux package entry"):
            self.examine(
                ["./mellow-desktop"], content={"mellow-desktop": split}, stable_root=root
            )

    def test_plain_package(self):
        self.examine()

    def test_linux_requires_the_signed_gecko_extension_before_signing(self):
        with self.assertRaisesRegex(ValueError, "uBlock Origin"):
            self.examine(include_blocker=False)
        with self.assertRaisesRegex(ValueError, "uBlock Origin"):
            self.examine(content={"gecko/mellow-ubo.xpi": b"older release"})

    def test_zip_checks_the_signed_gecko_extension_when_gecko_ships(self):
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
        self.enterContext(
            patch.dict(
                package["UBO"]["verify_archive"].__globals__, TREE=chromium_fixture.tree()
            )
        )
        examine("macos-arm64", base)
        with self.assertRaisesRegex(ValueError, "Gecko executable"):
            examine(
                "macos-arm64",
                base | {helper + "Resources/mellow-ubo.xpi": self.blocker},
            )
        for product, browser, path in (
            (
                "windows-x64",
                {"mellow-desktop.exe": web + chromium_fixture.DESKTOP,
                 "gecko/firefox.exe": b"gecko", **chromium_fixture.files(package)},
                "gecko/mellow-ubo.xpi",
            ),
            (
                "macos-x64",
                base | {helper + "MacOS/firefox": b"gecko"},
                helper + "Resources/mellow-ubo.xpi",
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
                    with self.assertRaisesRegex(ValueError, "uBlock Origin"):
                        examine(product, variant)

        windows = {
            "mellow-desktop.exe": web + chromium_fixture.DESKTOP,
            "gecko/firefox.exe": b"gecko",
            "gecko/mellow-ubo.xpi": self.blocker,
            **chromium_fixture.files(package),
        }
        with self.assertRaisesRegex(ValueError, "two Chromium"):
            examine("windows-x64", windows | {"cef/mellowcef.dll": b"stock"})
        for desktop in (web, chromium_fixture.DESKTOP):
            with self.assertRaisesRegex(ValueError, "Chromium|Rebuild"):
                examine("windows-x64", windows | {"mellow-desktop.exe": desktop})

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

    def test_linux_ships_one_complete_chromium_runtime(self):
        for name in LINUX_CHROMIUM:
            with self.subTest(missing=name), self.assertRaisesRegex(ValueError, "Chromium"):
                self.examine(skip=name)
        with self.assertRaisesRegex(ValueError, "two Chromium"):
            self.examine(["cef/mellowcef"])

    def test_linux_chromium_parts_come_from_one_build(self):
        # The file names are complete. Each time one file is from stock CEF, or
        # from a desktop that doesn't insist on uBlock Origin.
        web, exports = signing["release_linux"].PACKAGE["WEB"], LINUX_PARTS["cef-ubo/libcef.so"]
        for name, body in (
            ("mellow-desktop", web),
            ("mellow-desktop", b"older protocol" + chromium_fixture.DESKTOP),
            ("cef-ubo/mellowcef", web),
            ("cef-ubo/mellowcef", b"older protocol" + exports),
            ("cef-ubo/libcef.so", b"stock"),
            ("cef-ubo/libcef.so", exports.split()[0]),
        ):
            with self.subTest(name, body=body), self.assertRaisesRegex(ValueError, name):
                self.examine(content={name: body})
        # The texts can lie across the blocks in which the file is read.
        split = b"x" * (1024 * 1024 - 5) + exports
        self.examine(content={"cef-ubo/libcef.so": split})

    def test_unverified_blocker(self):
        with self.assertRaisesRegex(ValueError, "uBlock Origin"):
            self.examine(content={"cef-ubo/mellow-ublock/manifest.json": b"changed"})
        with self.assertRaisesRegex(ValueError, "uBlock Origin"):
            self.examine(["cef-ubo/mellow-ublock/extra.js"])


class EarlierChromium(unittest.TestCase):
    def test_outdated_helper_stops_before_creating_a_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            (directory / "mellowcef").write_bytes(b"MellowNext-Web-v0")
            result = subprocess.run(
                [
                    sys.executable, "-B", SCRIPTS / "test-browser-update.py",
                    "--package", directory / "unused.tar.gz",
                    "--prior-ubo", directory,
                ],
                cwd=directory,
                check=False,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 2)
            self.assertIn("helpers/cef/experimental/prior.py", result.stderr)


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
