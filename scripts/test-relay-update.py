#!/usr/bin/env python3
"""Check the Linux relay update command with disposable keys and a local HTTPS host."""

import argparse
import fcntl
import hashlib
import os
import runpy
import select
import shutil
import subprocess
import sys
import tarfile
import tempfile
from contextlib import contextmanager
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


def docker_archive(out, cpu="amd64"):
    path = out / PKG["PRODUCTS"][f"relay-docker-{cpu}"]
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


@contextmanager
def live_relay(program, directory):
    task = subprocess.Popen(
        [program, "serve-direct", directory, "127.0.0.1:0"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    try:
        log = b""
        while b"listening with mutual TLS" not in log:
            if len(log) > 1024 or not select.select([task.stdout], [], [], 10)[0]:
                raise AssertionError("The test relay did not start.")
            part = os.read(task.stdout.fileno(), 1024)
            assert part
            log += part
        yield task
    finally:
        task.terminate()
        try:
            task.wait(timeout=10)
        finally:
            task.kill()
            task.wait()
            task.stdout.close()
        assert task.returncode == 0


def install_and_upgrade(work, static):
    # Package the actual commands with a test root bound to this local server.
    verifier = TOOLS / "mellow-update"
    authority = Authority(work / "signers")
    rotated = Authority(work / "rotated", previous=authority)
    name = PKG["PRODUCTS"]["relay-linux-x64"]
    builder = runpy.run_path(str(SCRIPT / "relay-installer.py"))
    with mirror(work / "download", work) as server:

        def package(version, root):
            dist = work / f"package-{version}"
            args = ["--static", "x86_64"] if static else []
            subprocess.run(
                [SCRIPT / "relay-package.sh", *args],
                env=dict(
                    os.environ,
                    MELLOW_DIST=str(dist),
                    MELLOW_RELEASE_URL=server.url,
                    MELLOW_RELEASE_ROOT=str(root.root),
                    MELLOW_RELEASE_CHANNEL="preview",
                    MELLOW_RELEASE_BUILD=str(version),
                ),
                check=True,
                stdout=subprocess.DEVNULL,
            )
            return dist / name

        first = package(10, authority)
        next_build = package(11, rotated)
        old = authority.publish(verifier, work / "r10", [first], 10, 10)
        current = rotated.publish(
            verifier, work / "r11", [next_build], 11, 11, previous=old
        )
        home = work / "test home"
        home.mkdir()
        dest = home / "bin with ' and $"
        state = home / "state"
        env = {
            "PATH": os.defpath,
            "HOME": str(home),
            "MELLOW_INSTALL_DIR": str(dest),
            "XDG_STATE_HOME": str(state),
            **server.cert_env,
        }
        # The second platform isn't needed to install a local x64 package.
        first.with_name(builder["ARCHIVES"]["ARM64"]).write_bytes(b"unused")
        script = builder["installer"](first.parent, "https://example.invalid/")
        subprocess.run(
            ["sh", "-s", "--", "--from", first.parent],
            env=env,
            input=script,
            check=True,
            stdout=subprocess.DEVNULL,
        )
        store = dest / ".mellow-next-relay"
        active = store / "current"
        update = dest / NAME
        relay = dest / "mellow-relay"
        original = active.resolve()
        profile = home / "relay"
        run(relay, "init-direct", profile, "127.0.0.1:8443", env=env)
        before = (profile / "setup-code.txt").read_bytes()
        assert run(update, "status", env=env) == "relay-linux-x64 preview 10"
        server.repo = old
        assert "up to date" in run(update, "check", env=env)
        run(update, "install", 10, env=env, ok=False)
        server.repo = current
        run(update, "install", 11, env=env, ok=False)
        assert not files_only(server)
        checked = run(update, "check", env=env)
        assert "mellow-relay-update install 11" in checked
        run(update, "install", 12, env=env, ok=False)
        assert not files_only(server)
        with live_relay(relay, profile) as task:
            for fault in ("corrupt", "interrupt"):
                server.fault = fault
                run(update, "install", 11, env=env, ok=False)
                assert active.resolve() == original and task.poll() is None
                assert not list(state.rglob("package-*"))
            server.fault = None
            run(update, "install", 11, env=env)
            assert task.poll() is None
            assert Path(f"/proc/{task.pid}/exe").resolve().parent == original
            assert active.resolve().name == PKG["sha256"](next_build)
            assert relay.resolve().parent == active.resolve()
            assert run(update, "status", env=env) == "relay-linux-x64 preview 11"
            assert "up to date" in run(update, "check", env=env)
            assert (profile / "setup-code.txt").read_bytes() == before
        with live_relay(relay, profile) as task:
            assert Path(f"/proc/{task.pid}/exe").resolve().parent == active.resolve()
        assert original.is_dir() and not list(store.glob(".install.*"))
        assert not (store / ".switching").exists()
        # A signed archive with the wrong embedded version cannot activate.
        server.repo = rotated.publish(
            verifier, work / "mislabeled", [first], 12, 12, previous=current
        )
        run(update, "check", env=env)
        run(update, "install", 12, env=env, ok=False)
        assert run(update, "status", env=env) == "relay-linux-x64 preview 11"
        print("A live relay stayed on build 10 until restart. The next launch used build 11.")
        print("The installer rejected damaged, incomplete and mislabeled updates.")


def arm_downloads(work, runner):
    work.mkdir()
    authority = Authority(work / "signers")
    with mirror(work / "mirror", work) as server:
        args = [SCRIPT / "relay-package.sh", "--static", "aarch64"]
        subprocess.run(
            args, check=True, stdout=subprocess.DEVNULL,
            env=dict(
                os.environ,
                MELLOW_DIST=str(work / "release"),
                MELLOW_RELEASE_URL=server.url,
                MELLOW_RELEASE_ROOT=str(authority.root),
                MELLOW_RELEASE_CHANNEL="preview",
                MELLOW_RELEASE_BUILD="10",
            ),
        )
        program = TOOLS.parent / "aarch64-unknown-linux-musl/release" / NAME
        native = PKG["package"](work / "files", "arm64").rename(
            work / PKG["PRODUCTS"]["relay-linux-arm64"]
        )
        image = docker_archive(work, "arm64")
        server.repo = authority.publish(
            TOOLS / "mellow-update", work / "r11", [native, image], 11, 11
        )
        env = dict(PATH=os.defpath, HOME=str(work), **server.cert_env)
        assert run(runner, program, "status", env=env) == "relay-linux-arm64 preview 10"
        for package, flags in ((native, []), (image, ["--docker"])):
            result = run(runner, program, "check", *flags, env=env)
            assert PKG["sha256"](package) in result
            downloaded = run(runner, program, "download", "11", work, *flags, env=env)
            assert Path(downloaded).read_bytes() == package.read_bytes()
        assert len(files_only(server)) == 2
        print("The ARM64 client selected both ARM64 targets and verified the downloaded files.")


def main():
    if not __debug__ or os.uname().machine != "x86_64" or any(
        name.startswith("MELLOW_RELEASE_") or name == "MELLOW_TRIAL"
        for name in os.environ
    ):
        sys.exit("Use x64 Linux with Python assertions on and no release or trial settings.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--static", action="store_true", help="Exercise the x64 musl package.")
    parser.add_argument("--arm-runner", type=Path, help="Path to qemu-aarch64-static.")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mellow-relay-update-") as directory:
        work = Path(directory).resolve()
        try:
            exercise(work)
            install_and_upgrade(work, args.static)
            if args.arm_runner:
                arm_downloads(work / "arm", args.arm_runner.resolve())
        finally:
            build(work)
            if args.static:
                subprocess.run([SCRIPT / "relay-static.sh", "x86_64"], check=True)
            if args.arm_runner:
                subprocess.run([SCRIPT / "relay-static.sh", "aarch64"], check=True)


if __name__ == "__main__":
    main()
