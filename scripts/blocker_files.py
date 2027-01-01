"""The filter lists and the scriptlet library that every package carries.

The browser finds them in `blocking` next to its own program, or in the
resources of a Mac app. Each folder keeps its licence and source notes.
"""

import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Each folder with the licences and source notes it must not lose.
FOLDERS = {
    "lists": ("NOTICE.md", "CC-BY-SA-3.0.txt", "GPL-3.0.txt"),
    "ublock": ("LICENSE.txt", "SOURCE.md"),
}
# The script that makes the library. The package has the result.
SKIP = {"ublock/build.mjs"}


def files(resources=ROOT / "resources"):
    """Map each name in a package to the file in this checkout."""
    found = {}
    for folder, notices in FOLDERS.items():
        source = resources / folder
        names = [path for path in sorted(source.rglob("*")) if not path.is_dir()]
        for notice in notices:
            if source / notice not in names:
                raise ValueError(f"The licence file resources/{folder}/{notice} is missing.")
        for path in names:
            name = path.relative_to(resources).as_posix()
            if name in SKIP:
                continue
            if path.is_symlink() or not path.stat().st_size:
                raise ValueError(f"resources/{name} isn’t a regular file.")
            found["blocking/" + name] = path
    library = digest(found["blocking/ublock/library.json"].open("rb"))
    pin = json.loads((resources / "ublock/pin.json").read_text())
    if library != pin["library_sha256"]:
        raise ValueError("The scriptlet library differs from its pin.")
    return found


def digest(stream):
    with stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check(packaged, resources=ROOT / "resources"):
    """Compare the names and digests in a package with this checkout."""
    expected = {name: digest(path.open("rb")) for name, path in files(resources).items()}
    for name in sorted(expected.keys() | packaged.keys()):
        if packaged.get(name) != expected.get(name):
            problem = "is missing" if name not in packaged else "isn’t from this checkout"
            raise ValueError(f"{name} {problem}. Build the package again.")


def copy(destination):
    for name, path in files().items():
        target = destination / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(path.read_bytes())


if __name__ == "__main__":
    try:
        copy(Path(sys.argv[1]))
    except (ValueError, KeyError, OSError) as error:
        sys.exit(str(error))
