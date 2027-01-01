"""Stage the pinned Ladybird runtime or run the Windows integration checks."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# From https://download.ladybird.org/releases.json
VERSION = "2026.53.0"
INSTALLER = f"ladybird-{VERSION}-Windows-x64.exe"
URL = f"https://download.ladybird.org/windows/{VERSION}/{INSTALLER}"
SHA256 = "85115a546c21ca76d06085b0e9f901cca710f47da6d627a4e3cb2415b09cd060"
RUNTIME = {
    name: digest
    for digest, name in (
        line.split("  ", 1)
        for line in Path(__file__).with_suffix(".sha256").read_text().splitlines()
    )
}


def verify(name, source):
    if hashlib.file_digest(source, "sha256").hexdigest() != RUNTIME[name]:
        raise ValueError(f"{name} doesn’t match Ladybird {VERSION} for Windows.")


def package_files(root):
    # Never copy the uninstaller, the standalone driver, a user profile or
    # any other files the installer might have left beside the browser.
    result = {}
    for name in RUNTIME:
        path = root / name
        if not path.is_file() or path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"Missing package file {name}")
        with path.open("rb") as source:
            verify(name, source)
        result[f"ladybird/{name}"] = path
    return result


def stage(source, destination):
    files = package_files(source)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        for name, path in files.items():
            target = Path(tmp) / name
            target.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(path, target)
        (Path(tmp) / "ladybird").rename(destination)


def install():
    # A local user supplies their existing browser. Never run an installer on
    # a personal machine or a self-hosted runner.
    if (
        os.name != "nt"
        or os.environ.get("GITHUB_ACTIONS") != "true"
        or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
    ):
        raise SystemExit(
            "Pass --browser with the path to ladybird.exe. This script installs Ladybird only on a GitHub-hosted Windows runner."
        )
    return download(Path(tempfile.mkdtemp(dir=os.environ["RUNNER_TEMP"])))


def installer(work, archive=None):
    exe = archive or work / INSTALLER
    if archive is None:
        with urllib.request.urlopen(URL, timeout=90) as response, exe.open("xb") as target:
            shutil.copyfileobj(response, target)
    with exe.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != SHA256:
            raise SystemExit(f"Unexpected SHA-256 for {INSTALLER}.")
    return exe.resolve()


def install_args(destination):
    return [
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CURRENTUSER",
        "/NOICONS",
        f"/DIR={destination}",
    ]


def download(work):
    exe = installer(work)
    destination = work / "Ladybird"
    subprocess.run([exe, *install_args(destination)], check=True, timeout=180)
    return destination / "bin" / "ladybird.exe"


def extract_linux(destination, archive):
    if not sys.platform.startswith("linux"):
        raise SystemExit("Use --extract-linux on Linux.")
    from wayland_test import headless_display
    from x11_test import start_x

    destination.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="mellow-ladybird-") as directory:
        work = Path(directory).resolve()
        exe = installer(work, archive)
        home, prefix = work / "home", work / "wine"
        home.mkdir(mode=0o700)
        with headless_display(work, 1024, 768) as start:
            start_x(work, start, None, 1024, 768)
            env = dict(
                HOME=str(home), WINEPREFIX=str(prefix), WINEDEBUG="-all",
                WINEDLLOVERRIDES="mscoree,mshtml=", TMPDIR=str(work),
                XDG_RUNTIME_DIR=str(work), LANG="C.UTF-8", PATH=os.environ["PATH"],
                DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"],
            )
            try:
                subprocess.run(
                    ["wine", exe, *install_args(r"C:\Ladybird")], env=env, check=True, timeout=180
                )
                stage(prefix / "drive_c" / "Ladybird", destination)
            finally:
                subprocess.run(["wineserver", "-k"], env=env, timeout=10)
                subprocess.run(["wineserver", "-w"], env=env, timeout=15, check=True)


def check_window(env, browser, helper):
    # Cargo can put test binaries in a hashed build directory. Ask for
    # the actual executable and run it in a copy of the package layout.
    output = subprocess.check_output(
        [
            "cargo", "test", "--locked", "-p", "mellow-desktop", "--bin", "mellow-desktop",
            "--features", "windows-ladybird", "--no-run",
            "--message-format=json-render-diagnostics",
        ],
        cwd=ROOT, env=env,
    )
    (test,) = (
        Path(entry["executable"])
        for line in output.splitlines()
        if (entry := json.loads(line)).get("executable")
        and entry["target"]["name"] == "mellow-desktop"
        and entry["profile"]["test"]
    )
    name = "browser::installed_ladybird::menu_opens_a_regular_ladybird_tab"
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        program = shutil.copyfile(test, folder / "mellow-desktop.exe")
        shutil.copyfile(helper, folder / helper.name)
        stage(browser.parent.parent, folder / "ladybird")
        env.pop("MELLOW_LADYBIRD_RUNTIME", None)
        env.pop("MELLOW_LADYBIRD_BROWSER", None)
        result = subprocess.run(
            [program, "--exact", name, "--ignored", "--nocapture", "--test-threads=1"],
            cwd=ROOT, env=env, stdout=subprocess.PIPE,
        )
        sys.stdout.buffer.write(result.stdout)
        result.check_returncode()
        if b"test result: ok. 1 passed" not in result.stdout:
            raise RuntimeError("The Ladybird window check did not run.")


def check_blocking(env, browser, log):
    # The pipe tests start their own helper. Only they need the explicit
    # runtime path. The host tests still exercise relative package lookup.
    # On a failing test a browser child can outlive Cargo with inherited
    # handles. Read regular files at Cargo exit instead of awaiting pipe EOF.
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        result = subprocess.run(
            [
                "cargo", "test", "--locked", "-p", "mellow-ladybird-browser", *log,
                "--test", "blocking", "--", "--ignored", "--nocapture", "--test-threads=1",
            ],
            cwd=ROOT, env=dict(env, MELLOW_LADYBIRD_RUNTIME=str(browser)),
            stdout=output, stderr=errors,
        )
        output.seek(0)
        report = output.read()
        sys.stdout.buffer.write(report)
        sys.stdout.buffer.flush()
        errors.seek(0)
        shutil.copyfileobj(errors, sys.stderr.buffer)
    result.check_returncode()
    # The renderer signal and memory checks require Linux /proc.
    passed = re.search(rb"^test result: ok\. (\d+) passed;", report, re.MULTILINE)
    if not passed or int(passed[1]) < 13:
        raise RuntimeError("Expected at least 13 Ladybird blocking tests to pass.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--github-runner", action="store_true")
    source.add_argument("--browser", type=Path)
    source.add_argument("--extract-linux", type=Path, metavar="DESTINATION")
    parser.add_argument("--installer", type=Path)
    parser.add_argument("--window", action="store_true")
    args = parser.parse_args()
    if args.extract_linux:
        if args.window:
            parser.error("--window requires --github-runner or --browser.")
        extract_linux(args.extract_linux, args.installer)
        return
    if args.installer:
        parser.error("Use --installer with --extract-linux.")
    browser = (install() if args.github_runner else args.browser).resolve(strict=True)
    if not browser.is_file() or browser.name.lower() != "ladybird.exe":
        parser.error(
            "Choose ladybird.exe from the Ladybird Windows installation."
        )
    # Reuse the Windows desktop job's GPUI build for the window check.
    target = ROOT / "target"
    if not (args.github_runner and args.window):
        target /= "windows-ladybird"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))

    def cargo(*parts):
        subprocess.run(["cargo", *parts], cwd=ROOT, env=env, check=True)

    if not args.window:
        cargo("test", "--locked", "-p", "mellow-ladybird-browser")
    log = ["--features", "fixture-log"] if args.github_runner else []
    cargo("build", "--locked", "-p", "mellow-ladybird-browser", *log)
    helper = target / "debug" / "mellow-ladybird-browser.exe"
    if args.window:
        check_window(env, browser, helper)
        return
    if args.github_runner:
        # Exercise exactly the subset and relative lookup used by the ZIP.
        stage(browser.parent.parent, helper.parent / "ladybird")
        browser = helper.parent / "ladybird/bin/ladybird.exe"
        env.pop("MELLOW_LADYBIRD_RUNTIME", None)
        env.pop("MELLOW_LADYBIRD_BROWSER", None)
    else:
        env["MELLOW_LADYBIRD_RUNTIME"] = str(browser)
    check_blocking(env, browser, log)
    env["MELLOW_LADYBIRD_BROWSER"] = str(helper)
    for suite, *names in (("ladybird_browser",), ("color_scheme", "ladybird_")):
        cargo(
            "test",
            "--locked",
            "-p",
            "mellow-host",
            "--features",
            "windows-ladybird",
            "--test",
            suite,
            "--",
            *names,
            "--include-ignored",
            "--nocapture",
            "--test-threads=1",
        )


if __name__ == "__main__":
    main()
