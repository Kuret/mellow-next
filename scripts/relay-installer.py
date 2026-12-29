#!/usr/bin/env python3
"""Bind a Linux installer to one HTTPS release directory and two static archives."""

import argparse
import hashlib
import re
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

ARCHIVES = {
    "X64": "Mellow-Next-Relay-Linux-x64.tar.gz",
    "ARM64": "Mellow-Next-Relay-Linux-arm64.tar.gz",
}
TEMPLATE = Path(__file__).with_name("install-relay.sh.in")


def sha256(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected a regular release file at {path}.")
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def installer(directory, url):
    # The URL is inserted into a shell script. Accept only simple path segments
    # and DNS names, including a port for a private preview host.
    if not re.fullmatch(
        r"https://[a-zA-Z0-9.-]+(?::[0-9]{1,5})?(?:/[a-zA-Z0-9._~-]+)*/?", url
    ):
        raise ValueError("Use an HTTPS release URL without credentials or parameters.")
    parts = urlsplit(url)
    if (
        parts.port == 0
        or any(p in (".", "..") for p in parts.path.split("/"))
        or any(
            not p or p.startswith("-") or p.endswith("-")
            for p in parts.hostname.split(".")
        )
    ):
        raise ValueError("Check the hostname, port and path of the release URL.")
    script = TEMPLATE.read_text().replace("@BASE_URL@", url.rstrip("/"))
    for name, archive in ARCHIVES.items():
        script = script.replace(f"@SHA256_{name}@", sha256(directory / archive))
    return script.encode()


def bootstrap(directory, url):
    body = installer(directory, url)
    command = (
        TEMPLATE.with_name("install-relay-command.sh.in")
        .read_text()
        .strip()
        .replace("@BASE_URL@", url.rstrip("/"))
        .replace("@SHA256@", hashlib.sha256(body).hexdigest())
    )
    return body, command


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--command", action="store_true", help="Print the install command."
    )
    parser.add_argument("directory", type=Path)
    parser.add_argument("url")
    args = parser.parse_args()
    output = args.directory / "install.sh"
    try:
        body, command = bootstrap(args.directory, args.url)
        with tempfile.TemporaryDirectory(dir=args.directory) as stage:
            path = Path(stage) / output.name
            path.write_bytes(body)
            path.chmod(0o700)
            path.replace(output)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(command if args.command else f"{sha256(output)}  {output}")


if __name__ == "__main__":
    main()
