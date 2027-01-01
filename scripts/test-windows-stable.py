#!/usr/bin/env python3
"""Exercise the Windows release path on Linux with temporary keys and a local timestamp service."""

import hashlib
import os
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile

import release_windows

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, signing_args
from windows_fixture import WindowsAuthority

SIGNING = runpy.run_path(str(ROOT / "scripts/sign-windows.py"))
BUILD = 42


def build(path, settings):
    if not os.environ.get("MELLOW_WINDOWS_UBO_WORK"):
        raise SystemExit("Set MELLOW_WINDOWS_UBO_WORK to the patched Chromium build directory.")
    subprocess.run(
        [ROOT / "scripts/windows-cross.sh"],
        env={
            **os.environ,
            "MELLOW_DIST": str(path),
            "MELLOW_WITH_GECKO": "1",
            **settings,
        },
        cwd=ROOT,
        check=True,
    )
    return path / "Mellow-Next-Windows.zip"


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def substitute(signed, directory, entry, replacement):
    directory.mkdir()
    target = directory / signed.name
    with ZipFile(signed) as source, ZipFile(target, "x") as archive:
        for name in source.namelist():
            if name == entry:
                archive.write(replacement, name)
            else:
                with source.open(name) as original, archive.open(name, "w") as member:
                    shutil.copyfileobj(original, member, 1024 * 1024)
    return target


def exercise(work):
    release = Authority(work / "tuf")
    raw = build(
        work / "personal",
        {
            "MELLOW_RELEASE_ROOT": str(release.root),
            "MELLOW_RELEASE_CHANNEL": "stable",
            "MELLOW_RELEASE_URL": "https://updates.invalid/releases/",
            "MELLOW_RELEASE_BUILD": str(BUILD),
        },
    )
    publisher = WindowsAuthority(work / "publish")
    publisher.leaf("other", "codeSigning")
    digest = sha256(raw)
    signed_entries = []
    helper = "cef-ubo/mellowcef.dll"
    mixed = work / "mixed.dll"
    unstamped = work / "unstamped.dll"
    with publisher.timestamps() as server:

        def sign(path):
            signed_entries.append(path.name)
            if path.name == "mellowcef.dll":
                publisher.sign(path, mixed, server, "other")
                publisher.sign(path, unstamped)
            temporary = path.with_suffix(".signed")
            publisher.sign(path, temporary, server)
            temporary.replace(path)

        signed = SIGNING["package"](
            raw, digest, release.root.read_bytes(), BUILD, work / "staging", sign
        )

    assert sorted(signed_entries) == sorted(
        Path(n).name for n in release_windows.PUBLISHER
    )
    assert sha256(raw) == digest
    with ZipFile(raw) as before, ZipFile(signed) as after:
        assert before.namelist() == after.namelist()
        for name in before.namelist():
            with before.open(name) as original, after.open(name) as result:
                changed = (
                    hashlib.file_digest(original, "sha256").digest()
                    != hashlib.file_digest(result, "sha256").digest()
                )
                assert changed == (name in release_windows.PUBLISHER), name
    print(
        "Signed twelve files. All forty vendor binaries and all other entries kept their original contents."
    )

    def verify(
        path, tag, failure=None, pin=publisher.pin, authority=release, number=BUILD
    ):
        output = work / tag
        command = [
            ROOT / "scripts/update-repository.py",
            "--root",
            authority.root,
            *signing_args(authority.signers),
            "--channel",
            "stable",
            "--build",
            str(number),
            "--revision",
            "1",
            "--out",
            output,
            "--package",
            path,
        ]
        if pin:
            command.extend(["--windows-cert-sha256", pin, "--windows-ca", publisher.ca])
        result = subprocess.run(
            command, cwd=ROOT, timeout=240, capture_output=True, text=True, check=False
        )
        if failure is not None:
            assert result.returncode and failure in result.stderr, result.stderr
            assert not output.exists()
        else:
            assert result.returncode == 0, result.stderr
            assert (output / "metadata/timestamp.json").is_file()
            assert any((output / "metadata").glob("*targets.json"))

    verify(signed, "missing-pin", "--windows-cert-sha256", pin=None)
    verify(signed, "wrong-pin", "signing certificate", pin="00" * 32)
    verify(signed, "wrong-build", "build number", number=BUILD + 1)
    verify(signed, "wrong-root", "release root", authority=Authority(work / "other"))
    with tempfile.TemporaryDirectory(dir=work) as folder:
        wrong = substitute(signed, Path(folder) / "mixed", helper, mixed)
        verify(wrong, "mixed-signer", "signing certificate for mellowcef.dll")
        wrong.unlink()
        no_time = substitute(signed, Path(folder) / "missing", helper, unstamped)
        verify(no_time, "missing-time", "timestamp to mellowcef.dll")
    print(
        "Rejected missing and wrong fingerprints, a different root or build, a second publisher and a missing timestamp."
    )
    verify(signed, "signed")
    print("Verified the signed Windows package and its update metadata.")


def main():
    if not __debug__ or any(
        name.startswith("MELLOW_RELEASE_") or name == "MELLOW_TRIAL"
        for name in os.environ
    ):
        sys.exit("Use Python assertions and unset MELLOW_TRIAL and MELLOW_RELEASE_*.")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="mellow-windows-stable-") as tmp:
        work = Path(tmp).resolve()
        try:
            exercise(work)
        finally:
            # Leave the normal cross-build directory on the manual channel.
            build(work / "manual", {})


if __name__ == "__main__":
    main()
