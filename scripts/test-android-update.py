#!/usr/bin/env python3
"""Exercise the Android update menu with two local APKs and one-use release keys."""

import argparse
import hashlib
import json
import os
import re
import shutil
import ssl
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

from release_android import version_code

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, mirror, run


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").digest()


def signer(apk):
    pem = run("apksigner", "verify", "--print-certs-pem", apk)
    matches = re.findall(
        "-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----", pem, re.DOTALL
    )
    assert len(matches) == 1
    return ssl.PEM_cert_to_DER_cert(matches[0])


class Requests(list):
    def __init__(self, server, exchange):
        super().__init__()
        self.server = server
        self.exchange = exchange

    def append(self, item):
        path, headers = item
        (self.exchange / "request").touch()
        phase = self.exchange / "phase"
        step = phase.read_text() if phase.exists() else "idle"
        super().append((step, path, headers))
        if step == "cancel":
            self.server.fault = "pause"
        elif step == "retry":
            self.server.released.set()
            self.server.fault = None
        elif step == "download" and "/targets/" in path:
            # Give Robolectric the PackageInfo for the staged archive before
            # any bytes arrive. A real device gets this from PackageManager.
            (self.exchange / "transfer").touch()
            limit = time.monotonic() + 10
            while not (self.exchange / "registered").exists():
                if time.monotonic() > limit:
                    raise TimeoutError(
                        "The Android test did not register the signed APK."
                    )
                time.sleep(0.04)

    def verify(self):
        for step, path, headers in self:
            assert step in {"check", "cancel", "retry", "download"}, (step, path)
            assert path.startswith("/releases/") and "?" not in path
            assert not {"authorization", "cookie", "referer"}.intersection(
                key.lower() for key in headers
            )
        assert {step for step, path, _ in self if "/metadata/" in path} == {
            "check",
            "cancel",
            "retry",
            "download",
        }
        assert [step for step, path, _ in self if "/targets/" in path] == [
            "cancel",
            "download",
        ]
        assert self.server.started.is_set()


def exercise(work, screens):
    authority = Authority(work / "keys")
    exchange = work / "android"
    exchange.mkdir()
    user = work / "android-home"
    user.mkdir()
    target = ROOT / "android/app/build/channel/outputs/apk/debug/app-debug.apk"
    package = (
        work / json.loads((ROOT / "crates/update/products.json").read_text())["android"]
    )
    repo = work / "mirror"
    with mirror(work / "tls", repo) as server:
        server.requests = Requests(server, exchange)

        def gradle(build, *tasks):
            env = {
                **os.environ,
                "ANDROID_USER_HOME": str(user),
                "MELLOW_RELEASE_ROOT": str(authority.root),
                "MELLOW_RELEASE_CHANNEL": "preview",
                "MELLOW_RELEASE_URL": server.url,
                "MELLOW_RELEASE_BUILD": str(build),
            }
            if build == 41:
                env.update(server.cert_env)
            subprocess.run(
                [
                    ROOT / "android/gradlew",
                    "-p",
                    "android",
                    "--console=plain",
                    "--project-cache-dir",
                    work / "gradle",
                    *tasks,
                ],
                cwd=ROOT,
                env=env,
                check=True,
            )

        gradle(42, ":app:assembleDebug")
        shutil.copyfile(target, package)
        assert version_code(package) == 42
        signature = signer(package)
        (exchange / "signer.der").write_bytes(signature)
        run("zipalign", "-c", "-P", 16, 4, package)
        with zipfile.ZipFile(package) as archive:
            for abi in ("arm64-v8a", "x86_64"):
                data = archive.read(f"lib/{abi}/libmellow_android_update.so")
                assert (
                    authority.root.read_bytes() in data and server.url.encode() in data
                )
                assert not any(
                    key.read_bytes() in data for key in (work / "keys").glob("*.der")
                )
        authority.publish(ROOT / "target/release/mellow-update", repo, [package], 42, 1)
        print(
            "Build 42 passed the package, alignment, trust anchor and signing checks."
        )
        try:
            gradle(
                41,
                ":app:assembleDebug",
                ":app:testDebugUnitTest",
                "--tests",
                "*ReleaseExerciseTest",
                "--tests",
                "*MobileWindowTest.updateEntryOnlyAppearsInADirectReleaseBuild",
                f"-PmellowReleaseExercise={exchange}",
                *([f"-PmellowScreens={screens.resolve()}"] if screens else []),
            )
        finally:
            server.released.set()
        server.requests.verify()
        assert version_code(target) == 41 and signer(target) == signature
        result = exchange / "saved.apk"
        assert result.is_file() and digest(result) == digest(package)
        assert signer(result) == signature and version_code(result) == 42
        print(
            f"From Android build 41, cancelled the first transfer and saved the verified {result.stat().st_size:,}-byte build 42."
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if not __debug__ or any(
        k.startswith("MELLOW_RELEASE_") or k == "MELLOW_TRIAL" for k in os.environ
    ):
        parser.error(
            "Use Python assertions and unset MELLOW_TRIAL and MELLOW_RELEASE_*."
        )
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="mellow-android-update-") as tmp:
        try:
            exercise(Path(tmp).resolve(), args.screenshots)
        finally:
            subprocess.run(
                ["cargo", "build", "--locked", "-p", "mellow-android-update"],
                cwd=ROOT,
                check=True,
            )


if __name__ == "__main__":
    main()
