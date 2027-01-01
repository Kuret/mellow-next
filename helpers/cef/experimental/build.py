#!/usr/bin/env python3
"""Build the patched Linux x64 CEF with uBlock Origin support."""

import argparse
import hashlib
import json
import os
import platform
import shutil
import stat
import subprocess as sp
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SOURCES = json.loads((HERE / "sources.json").read_bytes())
PATCH = HERE / "ublock-origin.patch"
SETTINGS = HERE / "args.gn"
VERSION = Path("out/Mellow/gen/cef/include/cef_version.h")
EXTENSION = {
    "url": "https://github.com/gorhill/uBlock/releases/download/1.78.2/uBlock0_1.78.2.chromium.zip",
    "sha256": "2473a5c2dea1258df5e509a0ae952d605c970ceaa22170e9e6e3e01fd97a8863",
}


def verify_windows(runtime):
    version = f'#define CEF_VERSION "{SOURCES["cef"]["version"]}"'
    if version not in (runtime / "gen/cef/include/cef_version.h").read_text().splitlines():
        raise ValueError("Unexpected CEF version")
    flags = runtime / "gen/components/variations/service/buildflags.h"
    if "#define BUILDFLAG_INTERNAL_FIELDTRIAL_TESTING_ENABLED() (0)" not in flags.read_text().splitlines():
        raise ValueError("Rebuild CEF without Chromium’s field trial testing config.")
    exports = run(runtime, "llvm-readobj", "--coff-exports", "libcef.dll", capture=True)
    for symbol in ("cef_mellow_blocker_status_v2", "cef_mellow_background_v1"):
        if symbol not in exports.split():
            raise ValueError(f"Missing export {symbol}")


def run(cwd, *args, capture=False):
    return sp.run(
        args, cwd=cwd, check=True, text=True, stdout=sp.PIPE if capture else None
    ).stdout


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify(path, expected):
    if path.is_symlink() or digest(path) != expected:
        raise ValueError(f"Unexpected SHA-256 or symbolic link at {path}")


def download(cache, item):
    target = cache / item.get("filename", Path(item["url"]).name)
    if not target.exists():
        part = target.with_suffix(target.suffix + ".part")
        run(
            cache,
            "curl",
            "--fail",
            "--location",
            "--show-error",
            "--silent",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "2",
            "--output",
            part,
            item["url"],
        )
        verify(part, item["sha256"])
        part.rename(target)
    else:
        verify(target, item["sha256"])
    return target


def unpack(archive, dest, *options):
    dest.mkdir(parents=True, exist_ok=True)
    if archive.suffix == ".zip":
        # A tool package from Chromium's own package server.
        with zipfile.ZipFile(archive) as source:
            for entry in source.infolist():
                parts = Path(entry.filename).parts
                mode = entry.external_attr >> 16
                if entry.is_dir() or parts[0] == ".cipdpkg":
                    continue
                if Path(entry.filename).is_absolute() or ".." in parts or stat.S_ISLNK(mode):
                    raise ValueError(f"Unexpected entry {entry.filename!r} in {archive.name}")
                target = dest / entry.filename
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(source.read(entry))
                target.chmod(0o700 if mode & 0o111 else 0o600)
    else:
        run(
            dest,
            "tar",
            "--extract",
            "--file",
            archive,
            "--no-same-owner",
            "--no-same-permissions",
            *options,
        )


def checkout(work, source, tools):
    """Unpack Chromium and its host tools, then apply CEF's own patches."""
    cache = work / "cache"
    cache.mkdir(exist_ok=True)
    archive = download(cache, SOURCES["chromium"])
    packages = [(download(cache, tool), tool) for tool in tools]
    source.mkdir()
    unpack(archive, source, "--strip-components=1")

    # Several official LLVM archives share the same destination. The source
    # archive ships Linux copies of a few tools. Never mix two platforms.
    for _, tool in packages:
        if tool.get("replace"):
            shutil.rmtree(source / tool["dest"], ignore_errors=True)
    for archive, tool in packages:
        unpack(archive, source / tool["dest"])
    revision = source / "third_party/llvm-build/Release+Asserts/cr_build_revision"
    if revision.read_text().strip() != "llvmorg-24-init-14453-ge063be79-1":
        raise ValueError("Unexpected Chromium LLVM toolchain")

    cef = source / "cef"
    manifest = SOURCES["cef"]
    # CEF uses the branch history and merge base to generate the version.
    run(source, "git", "init", "--quiet", "-b", "master", cef)
    run(cef, "git", "remote", "add", "origin", manifest["repository"])
    run(
        cef,
        "git",
        "fetch",
        "--quiet",
        "--no-tags",
        "origin",
        f"{manifest['revision']}:refs/remotes/origin/8127",
        f"{manifest['master']}:refs/remotes/origin/master",
    )
    run(cef, "git", "checkout", "--quiet", "--detach", manifest["revision"])
    run(cef, "python3", "tools/version_manager.py", "-u", "--fast-check")
    report = run(cef, "python3", "tools/patcher.py", capture=True)
    if "118 patches total (118 applied, 0 skipped, 0 failed)" not in report:
        raise ValueError(report)
    for name, sha256 in SOURCES["before_patch"].items():
        verify(source / name, sha256)


def prepare(work, source):
    checkout(work, source, SOURCES["tools"])
    run(source, "patch", "-p1", "--fuzz=0", "--forward", "--batch", "-i", PATCH)
    (source / "out/Mellow").mkdir(parents=True, exist_ok=True)
    shutil.copyfile(SETTINGS, source / "out/Mellow/args.gn")


def fingerprint(source):
    pinned = {p.name: digest(p) for p in (HERE / "sources.json", PATCH, SETTINGS)}
    pinned["prepared"] = {p: digest(source / p) for p in SOURCES["before_patch"]}
    return pinned


def verify_prepared(work):
    source = work / "src"
    stamp = work / "prepared.json"
    if not stamp.is_file():
        raise ValueError(
            f"No completed preparation found. Choose a new --work directory outside {source}."
        )
    pinned = fingerprint(source)
    if json.loads(stamp.read_bytes()) != pinned:
        raise ValueError("CEF inputs changed. Start with a new --work directory.")
    verify(source / "out/Mellow/args.gn", pinned["args.gn"])


def prepared_source(work):
    source = work / "src"
    stamp = work / "prepared.json"
    os.environ.update(
        GIT_CEILING_DIRECTORIES=str(work),
        PATH=f"{source}/buildtools/linux64:{os.environ['PATH']}",
        PYTHONDONTWRITEBYTECODE="1",
    )
    if not source.exists():
        prepare(work, source)
        stamp.write_text(json.dumps(fingerprint(source), sort_keys=True))
    else:
        verify_prepared(work)
    return source


def build(work, jobs, prepare_only):
    source = prepared_source(work)
    run(source, "buildtools/linux64/gn", "gen", "out/Mellow", f"--threads={jobs}")
    ninja = ["ninja", "-C", "out/Mellow", "-j", str(jobs)]
    if prepare_only:
        ninja.append("-n")
    run(source, *ninja, "libcef", "cef_resources")
    if not prepare_only:
        expected = f'#define CEF_VERSION "{SOURCES["cef"]["version"]}"'
        if expected not in (source / VERSION).read_text().splitlines():
            raise ValueError("Built a different CEF version than expected")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, default=REPO / "target/cef-ubo")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--prepare-only", action="store_true")
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("Use an x86_64 Linux host.")
    if os.getuid() == 0:
        parser.error("Build CEF under an unprivileged user account.")
    if args.jobs < 1:
        parser.error("Use a positive number of jobs.")
    os.umask(0o077)
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    build(work, args.jobs, args.prepare_only)


if __name__ == "__main__":
    main()
