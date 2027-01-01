"""Check profile continuity across engine patches on loopback only."""

import hashlib
import json
import os
import re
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


def test_binary(*, extension=False):
    build = subprocess.check_output(
        [
            "cargo",
            "test",
            "--locked",
            "-p",
            "mellow-host",
            "--features",
            "patch-tests,extension-tests" if extension else "patch-tests",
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
            MELLOW_CEF_PRIOR="/prior/mellowcef", MELLOW_CEF_UBO="/current/mellowcef"
        )
    elif engine == "ubo":
        check_ubo_pair(before, after)
        env.update(
            MELLOW_CEF_PRIOR="/prior/mellowcef", MELLOW_CEF_UBO="/current/mellowcef"
        )
    else:
        env.update(MELLOW_GECKO_PRIOR="/prior/firefox", MELLOW_GECKO="/current/firefox")
    for key, value in env.items():
        cmd.extend(["--setenv", key, value])
    name = f"patch::{engine}_profile_patch"
    cmd.extend(
        ["--chdir", "/tmp", "/tmp/web", "--ignored", "--nocapture", "--exact", name]
    )
    result = subprocess.run(cmd, stdout=subprocess.PIPE, timeout=160, text=True, check=False)
    print(result.stdout)
    result.check_returncode()
    if f"test {name} ... ok" not in result.stdout:
        raise AssertionError(f"Missing test result for {name}.")


def check_saved_extension(before, after):
    name = "pipe::gecko::saved::tests::upgrade_signed_extension"
    report = subprocess.check_output(
        [
            "cargo", "test", "--locked", "-p", "mellow-host", "--lib",
            "--features", "patch-tests", "--", "--ignored", "--exact", name,
        ],
        env={
            **os.environ,
            "MELLOW_PRIOR_XPI": str(before / "mellow-ubo.xpi"),
            "MELLOW_CURRENT_XPI": str(after / "mellow-ubo.xpi"),
        },
        cwd=ROOT,
        text=True,
    )
    print(report)
    if f"test {name} ... ok" not in report:
        raise AssertionError(f"Missing test result for {name}.")


def current_ubo_helper(directory):
    # The fixture has an older extension but runs today's IPC protocol.
    # Check before building the test app or downloading a signed update.
    marker = re.search(
        rb'pub const WEB_PROTOCOL: &str = "([a-zA-Z0-9._-]+)"',
        (ROOT / "crates/surface/src/web.rs").read_bytes(),
    )[1]
    helper = directory / "mellowcef"
    if not helper.is_file() or not re.search(re.escape(marker) + rb"(?!\d)", helper.read_bytes()):
        raise ValueError(
            "The earlier Chromium uBlock Origin helper is missing or uses a different browser "
            "protocol. Run helpers/cef/experimental/prior.py with a new --destination directory. "
            "Pass that directory to --prior-ubo."
        )


def check_ubo_pair(before, after):
    for directory, expected in ((before, "1.78.0"), (after, "1.78.2")):
        manifest = json.loads((directory / "mellow-ublock/manifest.json").read_bytes())
        if manifest.get("version") != expected or manifest.get("manifest_version") != 2:
            raise ValueError(f"Expected uBlock Origin {expected} in {directory}.")
    print("Chromium · uBlock Origin 1.78.0 → 1.78.2")


def stock_helper():
    # Packages no longer ship it. Build the one that runs stock CEF, as an
    # earlier package did, from this checkout.
    target = ROOT / "target/cef"
    subprocess.run(
        [
            "cargo", "build", "--locked", "--release", "--bin", "mellowcef",
            "--manifest-path", ROOT / "helpers/cef/Cargo.toml",
        ],
        env={
            "CEF_PATH": str(target / "sdk"), **os.environ, "CARGO_TARGET_DIR": str(target),
        },
        cwd=ROOT,
        check=True,
    )
    return target / "release/mellowcef"


def compare(work, download, cef, gecko, ubo=False, prior_ubo=None):
    ubo = ubo or prior_ubo is not None
    current = work / "Mellow-Next"
    extract(download, work, ("Mellow-Next/cef-ubo/", "Mellow-Next/gecko/"))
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
    if not (cef or gecko or prior_ubo):
        return
    binary = test_binary(extension=prior_ubo is not None)
    if prior_ubo:
        exercise(binary, prior_ubo.resolve(), current / "cef-ubo", "ubo")
    if cef:
        with cef.open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != SHA256:
                raise ValueError("Use the pinned CEF 158.0.6 Linux client archive.")
        extract(cef, work, (f"{CEF_PRIOR}/Release/",))
        old = work / CEF_PRIOR / "Release"
        # Same CEF API, different Chromium patch and no extension.
        shutil.copy2(stock_helper(), old / "mellowcef")
        exercise(binary, old, current / "cef-ubo", "chromium")
    if gecko:
        copy_for_test(work / "earlier")
        check_saved_extension(work / "earlier/gecko", current / "gecko")
        exercise(binary, work / "earlier/gecko", current / "gecko", "gecko")
