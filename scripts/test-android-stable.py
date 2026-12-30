#!/usr/bin/env python3
"""Build a stable-channel test APK and verify it locally with disposable keys."""

import hashlib
import json
import os
import secrets
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, run, signing_args


def exercise(work):
    authority = Authority(work / "tuf")
    home = work / "android-home"
    home.mkdir()
    build = "42"
    subprocess.run(
        [
            ROOT / "android/gradlew",
            "-p",
            "android",
            "--project-cache-dir",
            work / "gradle",
            "--console=plain",
            ":app:assembleRelease",
            ":app:assembleDebug",
        ],
        cwd=ROOT,
        env={
            **os.environ,
            "ANDROID_USER_HOME": str(home),
            "MELLOW_RELEASE_ROOT": str(authority.root),
            "MELLOW_RELEASE_CHANNEL": "stable",
            "MELLOW_RELEASE_URL": "https://updates.invalid/releases/",
            "MELLOW_RELEASE_BUILD": build,
        },
        check=True,
    )

    # The certificate comes independently from the test key store.
    # No key or password bytes appear in a command argument or the APK.
    password = work / "password"
    password.write_text(secrets.token_hex(30))
    store = work / "test.p12"
    cert = work / "test.der"
    key = ["-alias", "exercise", "-keystore", store, "-storepass:file", password]
    run(
        "keytool",
        "-genkeypair",
        *key,
        "-storetype",
        "PKCS12",
        "-keyalg",
        "RSA",
        "-keysize",
        3072,
        "-validity",
        2,
        "-dname",
        "CN=Mellow temporary build test",
    )
    run("keytool", "-exportcert", *key, "-file", cert)
    pin = hashlib.sha256(cert.read_bytes()).hexdigest()
    outputs = ROOT / "android/app/build/channel/outputs/apk"
    name = json.loads((ROOT / "crates/update/products.json").read_text())["android"]

    def sign(variant, file):
        folder = work / variant
        folder.mkdir()
        target = folder / name
        run(
            "apksigner",
            "sign",
            "--ks",
            store,
            "--ks-key-alias",
            "exercise",
            "--ks-pass",
            f"file:{password}",
            "--out",
            target,
            outputs / variant / file,
        )
        return target

    apk = sign("release", "app-release-unsigned.apk")
    debug = sign("debug", "app-debug.apk")

    def verify(path, tag, digest, failure=None, source=authority):
        target = work / tag
        args = [
            ROOT / "scripts/update-repository.py",
            "--root",
            source.root,
            *signing_args(source.signers),
            "--out",
            target,
            "--channel",
            "stable",
            "--build",
            build,
            "--revision",
            "1",
            "--package",
            path,
        ]
        if digest:
            args.extend(["--android-cert-sha256", digest])
        result = subprocess.run(
            args, cwd=ROOT, timeout=180, capture_output=True, text=True, check=False
        )
        if failure is not None:
            assert result.returncode and failure in result.stderr, result.stderr
            assert not target.exists()
        else:
            assert result.returncode == 0, result.stderr
            assert (target / "metadata/timestamp.json").is_file()
            assert any((target / "metadata").glob("*targets.json"))
            print(result.stdout.strip())

    verify(apk, "missing-pin", None, "--android-cert-sha256")
    verify(apk, "wrong-pin", "00" * 32, "signing certificate")
    verify(debug, "debug-build", pin, "debug or test-only mode")
    verify(apk, "wrong-root", pin, "release root", Authority(work / "other"))
    print(
        "Rejected a missing fingerprint, a different signer, a debug APK and a different public root."
    )
    verify(apk, "signed", pin)
    print("Verified the signed Android release for ARM64 and x86-64.")


def main():
    if not __debug__ or any(
        name.startswith("MELLOW_RELEASE_") or name == "MELLOW_TRIAL"
        for name in os.environ
    ):
        sys.exit("Use Python assertions and unset MELLOW_TRIAL and MELLOW_RELEASE_*.")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="mellow-android-stable-") as tmp:
        try:
            exercise(Path(tmp).resolve())
        finally:
            subprocess.run(
                ["cargo", "build", "--locked", "-p", "mellow-android-update"],
                cwd=ROOT,
                check=True,
            )


if __name__ == "__main__":
    main()
