"""Check profile continuity across engine patches on loopback only."""

import hashlib
import json
import os
import shutil
import subprocess
import tarfile
from pathlib import Path

from prior_gecko import ROOT, copy_for_test

CEF_PRIOR = "cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89_linux64_client"
SHA256 = "a0a1ec481597ded8938e4775a4046c84e7cbaad7ecdc675bba46717b6517ff34"


def extract(archive, directory, prefixes):
    with tarfile.open(archive, "r|*") as source:
        for member in source:
            if not member.name.startswith(prefixes) or member.isdir():
                continue
            if not member.isfile() or ".." in Path(member.name).parts:
                raise ValueError(f"Unexpected entry at {member.name}.")
            source.extract(member, directory, filter="data")


def test_binary():
    build = subprocess.check_output(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "mellow-host",
            "--features",
            "patch-tests",
            "--test",
            "web",
            "--no-run",
            "--message-format=json",
        ],
        cwd=ROOT,
    )
    for event in map(json.loads, build.splitlines()):
        if event.get("executable") and event["target"]["name"] == "web":
            return event["executable"]
    raise RuntimeError("Couldn’t locate the host test binary.")


def exercise(binary, before, after, engine):
    # Expose only runtime libraries, fonts and the test files. No user
    # directories, display, service sockets, parent environment or network.
    cmd = ["bwrap", "--clearenv", "--unshare-net", "--unshare-pid", "--die-with-parent"]
    for path in (
        "/usr",
        "/lib",
        "/lib64",
        "/bin",
        "/etc/fonts",
        "/etc/ld.so.cache",
        "/var/cache/fontconfig",
    ):
        cmd.extend(["--ro-bind-try", path, path])
    cmd.extend(["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"])
    for src, dst in ((binary, "/tmp/web"), (before, "/prior"), (after, "/current")):
        cmd.extend(["--ro-bind", src, dst])
    env = {"HOME": "/tmp", "LANG": "C.UTF-8", "PATH": "/usr/bin:/bin"}
    if engine == "chromium":
        env.update(
            MELLOW_CEF_PRIOR="/prior/mellowcef", MELLOW_CEF_OSR="/current/mellowcef"
        )
    else:
        env.update(MELLOW_GECKO_PRIOR="/prior/firefox", MELLOW_GECKO="/current/firefox")
    for key, value in env.items():
        cmd.extend(["--setenv", key, value])
    name = f"patch::{engine}_profile_patch"
    cmd.extend(
        ["--chdir", "/tmp", "/tmp/web", "--ignored", "--nocapture", "--exact", name]
    )
    report = subprocess.check_output(cmd, timeout=160, text=True)
    print(report)
    if f"test {name} ... ok" not in report:
        raise AssertionError(f"Missing test result for {name}.")


def compare(work, download, cef, gecko, ubo=False):
    current = work / "Mellow-Next"
    prefixes = ["Mellow-Next/cef/", "Mellow-Next/gecko/"]
    if ubo:
        prefixes.append("Mellow-Next/cef-ubo/")
    extract(download, work, tuple(prefixes))
    if ubo:
        subprocess.run(
            [ROOT / "helpers/cef/experimental/check.sh"],
            cwd=ROOT,
            env={
                **os.environ,
                "MELLOW_CEF_UBO": str(current / "cef-ubo/mellowcef"),
                "MELLOW_GECKO": str(current / "gecko/firefox"),
            },
            check=True,
            timeout=360,
        )
    if not (cef or gecko):
        return
    binary = test_binary()
    if cef:
        with cef.open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != SHA256:
                raise ValueError("Use the pinned CEF 158.0.6 Linux client archive.")
        extract(cef, work, (f"{CEF_PRIOR}/Release/",))
        old = work / CEF_PRIOR / "Release"
        # Same CEF API, different Chromium patch. The helper is identical.
        shutil.copy2(current / "cef/mellowcef", old / "mellowcef")
        exercise(binary, old, current / "cef", "chromium")
    if gecko:
        copy_for_test(work / "earlier")
        exercise(binary, work / "earlier/gecko", current / "gecko", "gecko")
