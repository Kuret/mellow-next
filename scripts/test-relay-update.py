#!/usr/bin/env python3
"""Check the Linux relay update command with disposable keys and a local HTTPS host."""

import fcntl
import hashlib
import os
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, mirror, run

SCRIPT = ROOT / "scripts"
TOOLS = ROOT / os.environ.get("CARGO_TARGET_DIR", "target") / "release"
PKG = runpy.run_path(str(SCRIPT / "test-updates.py"))
NAME = "mellow-relay-update"


def build(work, release=None):
    command = ["cargo", "build", "--locked", "--release", "-p", "mellow-update"]
    env = dict(os.environ)
    if release:
        authority, url, version = release
        env.update(
            MELLOW_RELEASE_URL=url,
            MELLOW_RELEASE_ROOT=str(authority.root),
            MELLOW_RELEASE_CHANNEL="preview",
            MELLOW_RELEASE_BUILD=str(version),
        )
        command.extend(["--bin", NAME])
    subprocess.run(command, env=env, cwd=ROOT, check=True)
    target = work / (f"version-{version}" if release else "manual")
    shutil.copyfile(TOOLS / NAME, target)
    target.chmod(0o700)
    return target


def docker_archive(out):
    path = out / PKG["PRODUCTS"]["relay-docker-amd64"]
    with tarfile.open(path, "w:gz") as archive:
        for name in ("oci-layout", "index.json", "manifest.json"):
            archive.addfile(tarfile.TarInfo(name))
    return path


def files_only(server):
    return [url for url, _ in server.requests if "/targets/" in url]


def exercise(work):
    manual = build(work)
    verifier = TOOLS / "mellow-update"
    origin = Authority(work / "authority")
    second = PKG["package"](work / "packages", "test release")
    third = PKG["package"](work / "replacement", "another build")
    image = docker_archive(second.parent)
    two = origin.publish(verifier, work / "two", [second, image], 2, 2)
    three = origin.publish(verifier, work / "three", [third], 3, 3)
    with mirror(work / "https", two) as server:
        app = build(work, (origin, server.url, 1))
        state = work / "state"
        out = work / "verified downloads"
        out.mkdir()
        env = {
            "PATH": os.defpath,
            "HOME": str(work),
            "XDG_STATE_HOME": str(state),
            **server.cert_env,
            # Runtime variables must never replace a compiled trust anchor.
            "MELLOW_RELEASE_URL": "https://example.invalid/",
            "MELLOW_RELEASE_ROOT": str(work / "missing"),
        }

        def execute(*args, ok=True):
            return run(app, *args, env=env, ok=ok)

        assert run(manual, "status", env=env) == "relay-linux-x64 manual"
        run(manual, "check", env=env, ok=False)
        assert execute("status") == "relay-linux-x64 preview 1"
        assert not server.requests and not state.exists()
        execute("download", 2, out, ok=False)
        assert hashlib.sha256(second.read_bytes()).hexdigest() in execute("check")
        execute("download", 1, out, ok=False)
        execute("download", 2, out, "--docker", ok=False)
        assert not files_only(server) and not list(out.iterdir())
        print("Manual installs stayed offline. A check fetched metadata only.")

        updates = state / "mellow-next/relay-updates"
        fd = os.open(updates, os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            execute("check", ok=False)
        finally:
            os.close(fd)
        updates.chmod(0o755)
        execute("check", ok=False)
        updates.chmod(0o700)
        assert "relay-docker-amd64" in execute("check", "--docker")
        assert not files_only(server)
        saved = Path(execute("download", 2, out, "--docker"))
        assert saved.read_bytes() == image.read_bytes()
        execute("download", 2, out, "--docker", ok=False)
        saved.unlink()
        signed = Path(execute("download", 2, out))
        assert signed.read_bytes() == second.read_bytes()
        signed.unlink()
        print("One confirmation per package. Both downloads match their signed targets.")

        server.repo = three
        execute("download", 3, out, ok=False)
        execute("download", 2, out, ok=False)
        assert len(files_only(server)) == 2 and not list(out.iterdir())
        assert "build 3 " in execute("check")
        server.repo = two
        execute("check", ok=False)
        assert len(files_only(server)) == 2
        print("Rejected a release change after approval and an older signed repository.")


def main():
    if not __debug__ or os.uname().machine != "x86_64" or any(
        name.startswith("MELLOW_RELEASE_") or name == "MELLOW_TRIAL"
        for name in os.environ
    ):
        sys.exit("Use x64 Linux with Python assertions on and no release or trial settings.")
    with tempfile.TemporaryDirectory(prefix="mellow-relay-update-") as directory:
        work = Path(directory).resolve()
        try:
            exercise(work)
        finally:
            build(work)


if __name__ == "__main__":
    main()
