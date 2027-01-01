#!/usr/bin/env python3
"""Check the real desktop update menu on a disposable Wayland display."""

import argparse
import hashlib
import io
import os
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path

import release_gecko
from release_desktop import check_distribution
from wayland_test import checked, headless_display, wait_for, windows

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, mirror
from release_patch import compare, current_ubo_helper


def demo(directory):
    package = directory / "Mellow-Next-Linux-x64.tar.gz"
    builder = release_gecko.BUILDER
    builder["CACHE"].mkdir(exist_ok=True, parents=True)
    extension = builder["fetch"]("ublock.xpi")
    with tarfile.open(package, "w:gz") as archive:
        archive.add(extension, f"Mellow-Next/{release_gecko.BLOCKER}")
        for path in ("mellow-desktop", "Mellow-Next", "cef-ubo/mellowcef", "gecko/firefox"):
            data = os.urandom(96 * 1024)
            member = tarfile.TarInfo(f"Mellow-Next/{path}")
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))
    return package


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").digest()


def inspect(work, browser, server, package, output, *, channel="preview", current=False):
    sandbox = work / "wayland"
    sandbox.mkdir()
    with headless_display(sandbox, 1180, 800, keyring=True) as start:
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.2)
        home = sandbox / "home"
        downloads = home / "Downloads"
        downloads.mkdir()
        state = sandbox / "browser-state"
        window = start(
            "shell",
            browser,
            "--data",
            state,
            env={**os.environ, "HOME": str(home), **server.cert_env},
        )
        wait_for(lambda: windows("app.mellownext") or window.poll() is not None)
        assert window.poll() is None

        def proof(name):
            if output:
                output.mkdir(exist_ok=True, parents=True)
                checked("grim", "-o", "HEADLESS-1", output / f"{name}.png")

        time.sleep(0.4)
        assert not server.requests
        checked(
            "wtype",
            "-M",
            "ctrl",
            "-k",
            "t",
            "-m",
            "ctrl",
            "-s",
            "150",
            "-d",
            "8",
            "> browser updates",
            "-s",
            "90",
            "-k",
            "Return",
            "-s",
            "250",
        )
        proof("before")
        assert not server.requests
        checked("wtype", "-k", "Return")
        try:
            wait_for(lambda: list((state / "updates").glob("*/verified.json")))
        finally:
            time.sleep(0.3)
            proof("current" if current else "available")
        assert not any("/targets/" in path for path, _ in server.requests)
        if current:
            assert list(downloads.iterdir()) == []
            checked("wtype", "-k", "Escape", "-M", "ctrl", "-k", "q", "-m", "ctrl")
            assert window.wait(timeout=10) == 0
            return
        server.fault = "pause"
        checked("wtype", "-k", "Return")
        try:
            assert server.started.wait(timeout=10)
            wait_for(lambda: list(downloads.glob(".mellow-update-*")))
            time.sleep(0.2)
            proof("saving")
            checked("wtype", "-k", "Return")
            wait_for(lambda: not list(downloads.iterdir()))
        finally:
            server.fault = None
            server.released.set()
        time.sleep(0.25)
        proof("cancelled")
        print(
            "Cancelling a partial download removed the staging file and left the window open."
        )
        receipt = next((state / "updates").glob("*/verified.json"))

        def recheck(*keys):
            stamp = receipt.stat().st_mtime_ns
            checked("wtype", *keys, "-k", "Return")
            wait_for(lambda: receipt.stat().st_mtime_ns != stamp)
            time.sleep(0.35)

        recheck()
        checked("wtype", "-k", "Return")
        try:
            waited = wait_for(
                lambda: next(
                    downloads.glob(f"{channel}-2-Mellow-Next-Linux-x64.tar.gz"), None
                ),
                seconds=90,
            )
        finally:
            time.sleep(0.4)
            proof("ready")
        assert digest(waited) == digest(package)
        assert len(list(downloads.iterdir())) == 1
        recheck("-k", "Down", "-s", "80", "-k", "Down", "-s", "80")
        wait_for(lambda: not list(downloads.glob(".mellow-update-*")))
        proof("rechecked")
        assert sum("/targets/" in path for path, _ in server.requests) == 2
        assert window.poll() is None
        checked("wtype", "-k", "Escape", "-M", "ctrl", "-k", "q", "-m", "ctrl")
        assert window.wait(timeout=10) == 0
        print(
            "The desktop waited for the update check and the download, verified the archive and saved it in a temporary Downloads folder."
        )
        return waited


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    parser.add_argument(
        "--package",
        type=Path,
        help="Use a real personal Linux package instead of fixtures.",
    )
    parser.add_argument(
        "--prior-cef",
        type=Path,
        help="Test the upgrade from the earlier CEF Linux client archive.",
    )
    parser.add_argument(
        "--prior-gecko",
        action="store_true",
        help="Test the upgrade from the earlier Gecko fixture.",
    )
    parser.add_argument(
        "--chromium-ubo",
        action="store_true",
        help="Test the optional Chromium uBlock Origin helper in the downloaded Linux package.",
    )
    parser.add_argument(
        "--prior-ubo",
        type=Path,
        help="Test the Chromium uBlock Origin upgrade from the earlier fixture directory.",
    )
    args = parser.parse_args()
    check_engines = args.prior_cef or args.prior_gecko or args.chromium_ubo or args.prior_ubo
    if check_engines and not args.package:
        parser.error(
            "Provide the browser archive with --package for an engine upgrade."
        )
    if not __debug__ or any(
        k.startswith("MELLOW_RELEASE_") or k == "MELLOW_TRIAL" for k in os.environ
    ):
        parser.error(
            "Run with Python assertions enabled, and without MELLOW_TRIAL or MELLOW_RELEASE_*."
        )
    if args.prior_ubo:
        try:
            current_ubo_helper(args.prior_ubo)
        except ValueError as exc:
            parser.error(str(exc))
    os.umask(0o077)
    build = ["cargo", "build", "--locked", "--release", "-p", "mellow-desktop"]
    with tempfile.TemporaryDirectory(prefix="mellow-update-ui-") as tmp:
        work = Path(tmp)
        authority = Authority(work / "authority")
        package = args.package or demo(work)
        repo = authority.publish(
            ROOT / "target/release/mellow-update", work / "repo", [package], 2, 2
        )
        with mirror(work / "mirror", repo) as server:
            channel = {
                "MELLOW_RELEASE_ROOT": str(authority.root),
                "MELLOW_RELEASE_URL": server.url,
                "MELLOW_RELEASE_CHANNEL": "preview",
                "MELLOW_RELEASE_BUILD": "1",
            }
            try:
                subprocess.run(
                    build, cwd=ROOT, env={**os.environ, **channel}, check=True
                )
                app = ROOT / "target/release/mellow-desktop"
                check_distribution(app, "preview", 1, authority.root.read_bytes())
                download = inspect(
                    work,
                    app,
                    server,
                    package,
                    args.screenshots,
                )
            finally:
                # Restore the normal build without the throwaway trust anchor.
                subprocess.run(build, cwd=ROOT, check=True)
        if check_engines:
            compare(
                work, download, args.prior_cef, args.prior_gecko, args.chromium_ubo, args.prior_ubo
            )


if __name__ == "__main__":
    main()
