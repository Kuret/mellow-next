#!/usr/bin/env python3
"""Check the relay archives against the local build before adding them to a private trial."""

import argparse
import hashlib
import io
import json
import os
import runpy
import shutil
import stat
import subprocess
import tarfile
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
BUILDER = runpy.run_path(str(ROOT / "scripts/relay-installer.py"))
SHA256 = BUILDER["sha256"]
ARCHES = [("x86_64", "x64", "amd64"), ("aarch64", "arm64", "arm64")]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def private(folder):
    info = folder.lstat()
    require(
        stat.S_ISDIR(info.st_mode)
        and info.st_uid == os.geteuid()
        and stat.S_IMODE(info.st_mode) == 0o700,
        f"Expected a private directory at {folder}.",
    )


def linux_archive(path, programs):
    prefix = "Mellow-Next-Relay"
    expected = {f"{prefix}/{name}": source for name, source in programs.items()}
    with tarfile.open(path, "r:gz") as archive:
        for member in archive:
            if member.isdir() and member.name == prefix:
                continue
            require(
                member.isfile() and member.name in expected,
                f"Unexpected file in {path}.",
            )
            source = expected.pop(member.name)
            with archive.extractfile(member) as content:
                require(
                    hashlib.file_digest(content, "sha256").hexdigest()
                    == SHA256(source),
                    f"Build mismatch for {member.name}.",
                )
    require(not expected, f"Incomplete archive at {path}.")


def docker_archive(path, arch, relay):
    # The scratch image has exactly two filesystem entries. Validate its
    # actual layers so a stray data file cannot become part of a download.
    with tarfile.open(path, "r:gz") as archive:
        (manifest,) = json.load(archive.extractfile("manifest.json"))
        config = json.load(archive.extractfile(manifest["Config"]))
        settings = config["config"]
        require(
            config["os"] == "linux"
            and config["architecture"] == arch
            and manifest["RepoTags"] == [f"mellow-next-relay:preview-{arch}"]
            and settings["User"] == "65532:65532"
            and settings["Entrypoint"] == ["/mellow-relay"]
            and settings["Cmd"] == ["serve-direct", "/data/relay"]
            and settings["Volumes"] == {"/data": {}},
            f"Unexpected image configuration in {path}.",
        )
        expected = {"data", "mellow-relay"}
        for name in manifest["Layers"]:
            data = archive.extractfile(name).read()
            with tarfile.open(fileobj=io.BytesIO(data)) as layer:
                for item in layer:
                    require(item.name in expected, f"Unexpected layer in {path}.")
                    expected.remove(item.name)
                    if item.name == "data":
                        require(
                            item.isdir()
                            and item.mode == 0o700
                            and item.uid == item.gid == 65532,
                            f"Expected a private Docker volume in {path}.",
                        )
                    else:
                        require(
                            item.isfile()
                            and item.mode == 0o555
                            and hashlib.file_digest(
                                layer.extractfile(item), "sha256"
                            ).hexdigest()
                            == SHA256(relay),
                            f"Relay image mismatch in {path}.",
                        )
        require(not expected, f"Incomplete image in {path}.")


def stage_files(source, stage, url):
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    for cpu, linux, docker in ARCHES:
        folder = target / f"{cpu}-unknown-linux-musl/release"
        native = stage / f"Mellow-Next-Relay-Linux-{linux}.tar.gz"
        image = stage / f"Mellow-Next-Relay-Docker-{docker}.tar.gz"
        for path in (native, image):
            origin = source / path.name
            require(
                not origin.is_symlink() and origin.is_file(), f"Missing {path.name}."
            )
            shutil.copyfile(origin, path)
        programs = {
            "mellow-relay": folder / "mellow-relay",
            "mellow-rescue": folder / "mellow-rescue",
            "mellow-relay-update": folder / "mellow-relay-update",
            "mellow-sync": ROOT / "scripts/mellow-sync",
            "PERSONAL-SYNC.md": ROOT / "docs/PERSONAL-SYNC.md",
        }
        linux_archive(native, programs)
        docker_archive(image, docker, programs["mellow-relay"])
    (stage / "install.sh").write_bytes(BUILDER["installer"](stage, url))
    checks = "".join(
        f"{SHA256(path)}  {path.name}\n" for path in sorted(stage.iterdir())
    )
    (stage / "SHA256SUMS").write_text(checks)


def publish(root, source):
    files = root / "files"
    private(root)
    private(files)
    private(files / "personal")
    endpoint = urlsplit((root / "target").read_text().strip())
    require(
        endpoint.scheme == "wss" and endpoint.path == "/v1/live",
        "Check the trial endpoint.",
    )
    url = f"https://{endpoint.netloc}/personal/server"
    final = files / "server"
    with tempfile.TemporaryDirectory(prefix=".server.", dir=files) as folder:
        stage = Path(folder)
        stage_files(source, stage, url)
        require(not final.is_symlink(), "Choose a regular download directory.")
        if final.exists():
            private(final)
            require(
                {p.name for p in final.iterdir()} == {p.name for p in stage.iterdir()}
                and all(p.is_file() and not p.is_symlink() for p in final.iterdir()),
                "Check the files in the existing server directory.",
            )
            subprocess.run(["mv", "-T", "--exchange", "--", stage, final], check=True)
        else:
            subprocess.run(["mv", "-T", "--no-clobber", "--", stage, final], check=True)
            require(not stage.exists(), "Another release was published during setup.")
    print(f"Relay packages ready at {url}/")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trial_root", type=Path)
    parser.add_argument("release", type=Path)
    args = parser.parse_args()
    publish(args.trial_root.absolute(), args.release)
