import base64
import hashlib
import io
import sys
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_android import (
    ANDROID,
    ARCHITECTURES,
    REQUIRED,
    check_loads,
    check_stable,
    fingerprint,
    manifest_version,
    require_certificate,
    stable_libraries,
    stable_manifest,
)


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

    def test_signing_pin_matches_one_verified_certificate(self):
        def pem(blob):
            body = base64.b64encode(blob).decode()
            return f"-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n"

        expected = hashlib.sha256(b"first").hexdigest()
        report = "Number of signers: 1\n" + pem(b"first")
        require_certificate(report, expected)
        require_certificate(report, bytes.fromhex(expected).hex(":").upper())
        for wrong in (
            "",
            report.replace("signers: 1", "signers: 2"),
            report + pem(b"second"),
            "Number of signers: 1\n" + pem(b"second"),
            report.replace("CERTIFICATE", "PUBLIC KEY"),
        ):
            with self.assertRaises(ValueError):
                require_certificate(wrong, expected)
        for malformed in ("", "aa", expected * 2, expected + ":", "0x" + expected):
            with self.assertRaises(ValueError):
                fingerprint(malformed)
        with self.assertRaisesRegex(ValueError, "android-cert-sha256"):
            check_stable("preview.apk", 42, None, b"root")

    def test_stable_manifest_rejects_preview_debug_and_split_builds(self):
        xml = f"""<manifest xmlns:android="{ANDROID[1:-1]}"
              package="app.mellownext" android:versionCode="42">
            <application android:allowBackup="false">
              <meta-data android:name="app.mellownext.release.channel" android:value="stable"/>
            </application>
        </manifest>"""
        stable_manifest(xml, 42)
        for attr in (
            'android:debuggable="true"',
            'android:testOnly="true"',
            'android:debuggable="@bool/debug"',
        ):
            with self.assertRaises(ValueError):
                stable_manifest(
                    xml.replace("<application ", f"<application {attr} "), 42
                )
        for wrong in (
            b"not xml",
            xml.replace("stable", "preview"),
            xml.replace("stable", "off"),
            xml.replace("42", "41"),
            xml.replace("allowBackup", "ignored"),
            xml.replace("app.mellownext", "app.mellownext.checks"),
            xml.replace("<manifest ", '<manifest split="extra" '),
            xml.replace("<manifest ", '<manifest android:versionCodeMajor="1" '),
        ):
            with self.assertRaises(ValueError):
                stable_manifest(wrong, 42)

    def test_every_load_segment_supports_sixteen_kilobyte_pages(self):
        abi = "arm64-v8a"
        header = b"<stdin>:\tfile format elf64-littleaarch64\n"
        load = b"    LOAD off    0x2100 vaddr 0x6100 paddr 0x6100 align 2**14\n"
        check_loads(abi, header + load + load.replace(b"14", b"16"))
        for invalid in (
            header,
            load,
            header + load + load.replace(b"**14", b"**12"),
            header + load.replace(b"0x2100", b"0x1100"),
            header + load[:40],
        ):
            with self.assertRaises(ValueError):
                check_loads(abi, invalid)
        with self.assertRaises(ValueError):
            check_loads("x86_64", header + load)

    def test_each_architecture_needs_the_expected_updater_and_root(self):
        def report(*_, input):
            return (
                b"file format "
                + input.split(b" ")[0]
                + b"\nLOAD off 0x0 vaddr 0x0 paddr 0x0 align 2**14\n"
            )

        def check(skip=None, old=None):
            data = io.BytesIO()
            with zipfile.ZipFile(data, "w") as archive:
                for abi, kind in ARCHITECTURES.items():
                    for name in sorted(REQUIRED):
                        if (abi, name) != skip:
                            contents = kind.encode() + (
                                b" old" if (abi, name) == old else b" current"
                            )
                            archive.writestr(f"lib/{abi}/{name}", contents)
            with (
                zipfile.ZipFile(data) as archive,
                patch("release_android.subprocess.check_output", side_effect=report),
            ):
                stable_libraries(archive, b"current")

        check()
        for abi in ARCHITECTURES:
            with self.assertRaisesRegex(ValueError, "root"):
                check(old=(abi, "libmellow_android_update.so"))
            for name in REQUIRED:
                with self.assertRaisesRegex(ValueError, "Missing"):
                    check(skip=(abi, name))
