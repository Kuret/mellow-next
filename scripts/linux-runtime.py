#!/usr/bin/env python3
"""Check every ELF in a Linux release against Debian 12's x86-64 ABI limits."""

import argparse
import os
import re
import subprocess
from pathlib import Path

LIMITS = {
    "GLIBC": (2, 36),
    "GLIBCXX": (3, 4, 30),
    "CXXABI": (1, 3, 13),
    "GCC": (12, 0, 0),
}
SPECIAL = {"GLIBC_ABI_DT_RELR", "CXXABI_TM_1", "CXXABI_FLOAT128"}


def incompatible(version_info):
    # A library can define symbols at higher levels than it needs.
    needs = version_info.partition("Version needs section")[2]
    problems = set()
    for symbol in re.findall(r"\bName:\s+(\S+)", needs):
        name, _, version = symbol.partition("_")
        if name not in LIMITS or symbol in SPECIAL:
            continue
        if (
            not re.fullmatch(r"[0-9]+(?:\.[0-9]+)*", version)
            or tuple(map(int, version.split("."))) > LIMITS[name]
        ):
            problems.add(symbol)
    return sorted(problems)


def audit(root):
    count = 0
    failures = []
    for path in sorted(root.rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        with path.open("rb") as stream:
            if stream.read(4) != b"\x7fELF":
                continue
        count += 1
        output = subprocess.check_output(
            ["readelf", "-WV", "--", path], env={**os.environ, "LC_ALL": "C"}, text=True
        )
        bad = incompatible(output)
        if bad:
            failures.append(f"{path.relative_to(root)} requires {', '.join(bad)}")
    if failures:
        raise ValueError("Runtime versions outside Debian 12 limits\n" + "\n".join(failures))
    if not count:
        raise ValueError(f"No ELF files found in {root}")
    return count


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path)
    try:
        count = audit(cli.parse_args().directory)
    except ValueError as exc:
        raise SystemExit(str(exc)) from exc
    print(f"Checked runtime versions in {count} ELF files.")
