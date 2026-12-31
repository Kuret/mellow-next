"""Run a real loopback browser check with the Windows Ladybird alpha."""

import argparse
import hashlib
import os
import shutil
import subprocess
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# From https://download.ladybird.org/releases.json
VERSION = "2026.53.0"
INSTALLER = f"ladybird-{VERSION}-Windows-x64.exe"
URL = f"https://download.ladybird.org/windows/{VERSION}/{INSTALLER}"
SHA256 = "85115a546c21ca76d06085b0e9f901cca710f47da6d627a4e3cb2415b09cd060"


def install():
    # A local user supplies their existing driver. Never run an installer on
    # a personal machine or a self-hosted runner.
    if (
        os.name != "nt"
        or os.environ.get("GITHUB_ACTIONS") != "true"
        or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
    ):
        raise SystemExit(
            "Pass --driver with the path to ladybird-driver.exe. This script installs Ladybird only on a GitHub-hosted Windows runner."
        )
    return download(Path(tempfile.mkdtemp(dir=os.environ["RUNNER_TEMP"])))


def download(work):
    exe = work / INSTALLER
    with urllib.request.urlopen(URL, timeout=90) as response, exe.open("xb") as target:
        shutil.copyfileobj(response, target)
    with exe.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != SHA256:
            raise SystemExit(f"Unexpected SHA-256 for {INSTALLER}.")
    destination = work / "Ladybird"
    subprocess.run(
        [
            exe,
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CURRENTUSER",
            "/NOICONS",
            f"/DIR={destination}",
        ],
        check=True,
        timeout=180,
    )
    return destination / "bin" / "ladybird-driver.exe"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--github-runner", action="store_true")
    source.add_argument("--driver", type=Path)
    args = parser.parse_args()
    driver = (install() if args.github_runner else args.driver).resolve(strict=True)
    if not driver.is_file() or driver.name.lower() != "ladybird-driver.exe":
        parser.error(
            "Choose ladybird-driver.exe from the Ladybird Windows installation."
        )
    target = ROOT / "target" / "windows-ladybird"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))

    def cargo(*parts):
        subprocess.run(["cargo", *parts], cwd=ROOT, env=env, check=True)

    cargo("test", "--locked", "-p", "mellow-ladybird-browser")
    log = ["--features", "fixture-log"] if args.github_runner else []
    cargo("build", "--locked", "-p", "mellow-ladybird-browser", *log)
    helper = target / "debug" / "mellow-ladybird-browser.exe"
    env.update(MELLOW_LADYBIRD_DRIVER=str(driver), MELLOW_LADYBIRD_BROWSER=str(helper))
    cargo(
        "test",
        "--locked",
        "-p",
        "mellow-host",
        "--features",
        "windows-ladybird",
        "--test",
        "ladybird_browser",
        "--",
        "--include-ignored",
        "--nocapture",
    )


if __name__ == "__main__":
    main()
