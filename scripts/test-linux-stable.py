#!/usr/bin/env python3
"""Build a Linux release, download it through the browser and launch the verified copy."""

import argparse
import os
import runpy
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from release_desktop import check_distribution

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, mirror

inspect = runpy.run_path(str(ROOT / "scripts/test-browser-update.py"))["inspect"]


def exercise(work, output, build, app):
    keys = Authority(work / "tuf")
    repo = work / "repository"
    with mirror(work / "mirror", repo) as server:
        env = {
            **os.environ,
            "MELLOW_DIST": str(work / "package"),
            "MELLOW_RELEASE_ROOT": str(keys.root),
            "MELLOW_RELEASE_CHANNEL": "stable",
            "MELLOW_RELEASE_URL": server.url,
            "MELLOW_RELEASE_BUILD": "1",
            "MELLOW_WITH_GECKO": "1",
        }
        subprocess.run(build, cwd=ROOT, env=env, check=True)
        executable = work / "mellow-desktop"
        # Cargo can replace the build artifact during the next compile.
        executable.write_bytes(app.read_bytes())
        executable.chmod(0o700)
        check_distribution(executable, "stable", 1, keys.root.read_bytes())
        env["MELLOW_RELEASE_BUILD"] = "2"
        subprocess.run(
            [ROOT / "scripts/linux-package.sh"], cwd=ROOT, env=env, check=True
        )
        package = work / "package/Mellow-Next-Linux-x64.tar.gz"
        keys.publish(
            ROOT / "target/release/mellow-update",
            repo,
            [package],
            2,
            1,
            channel="stable",
        )
        saved = inspect(work, executable, server, package, output, channel="stable")

        # Only unpack the locally generated archive after a byte-for-byte
        # comparison of the verified download with the build host's copy.
        fresh = work / "extracted"
        with tarfile.open(saved, "r|gz") as archive:
            archive.extractall(fresh, filter="data")
        browser = fresh / "Mellow-Next"
        check_distribution(
            browser / "mellow-desktop", "stable", 2, keys.root.read_bytes()
        )
        server.requests.clear()
        inspect(
            fresh,
            browser / "Mellow-Next",
            server,
            package,
            output / "installed" if output else None,
            channel="stable",
            current=True,
        )
        print(
            "The downloaded browser started and checked the same release without downloading it again."
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    if not __debug__ or any(
        name.startswith("MELLOW_RELEASE_") or name == "MELLOW_TRIAL"
        for name in os.environ
    ):
        parser.error(
            "Use Python assertions and unset MELLOW_TRIAL and MELLOW_RELEASE_*."
        )
    os.umask(0o077)
    compat = os.environ.get("MELLOW_LINUX_COMPAT_ROOT")
    if compat:
        build = [ROOT / "scripts/linux-baseline.sh", compat]
        app = ROOT / "target/linux-compat/bin/release/mellow-desktop"
    else:
        build = ["cargo", "build", "--locked", "--release", "-p", "mellow-desktop"]
        app = ROOT / "target/release/mellow-desktop"
    with tempfile.TemporaryDirectory(prefix="mellow-linux-stable-") as tmp:
        try:
            exercise(Path(tmp).resolve(), args.screenshots, build, app)
        finally:
            subprocess.run(build, cwd=ROOT, check=True)
            assert b"MellowRelease/v1/" not in app.read_bytes()


if __name__ == "__main__":
    main()
