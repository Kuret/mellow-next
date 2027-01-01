"""Choose GitHub checks for the entire push to master."""

import json
import os
import subprocess
from pathlib import Path

ALL = frozenset(("core", "windows", "macos", "ios", "ladybird", "android"))
DESKTOP = frozenset(("windows", "macos"))
# First matching prefix selects hosted jobs and local suite groups.
SCOPE = json.loads(Path(__file__).with_name("release_suites.json").read_text())["paths"]


def select(paths):
    hosted, local = set(), set()
    for path in paths:
        for prefixes, names, groups in SCOPE:
            if path.startswith(tuple(prefixes)):
                hosted.update(ALL if names == ["*"] else names)
                local.update(groups)
                break
        else:
            return ALL, {"*"}, True
    return hosted, local, False


def checks(paths):
    return select(paths)[0]


def pushed(before):
    # A recreated branch or an unavailable base must never skip a native job.
    if not before or before == "0" * 40:
        return ALL
    try:
        # Count both sides of renames. GitHub path filters can miss changes
        # beyond the first 300 files, so compare the two trees locally.
        changed = subprocess.check_output(
            ["git", "diff", "-z", "--no-renames", "--name-only", before, "HEAD", "--"]
        )
    except subprocess.CalledProcessError:
        return ALL
    return checks(os.fsdecode(path) for path in changed.split(b"\0") if path)


if __name__ == "__main__":
    choice = os.environ.get("CHECKS") or "push"
    if choice == "push":
        selected = pushed(os.environ.get("BEFORE"))
    elif choice == "windows":
        selected = {"windows", "ladybird"}
    elif choice == "all":
        selected = ALL
    else:
        assert choice in ALL
        selected = {choice}
    print("Selected", ", ".join(sorted(selected)) or "local checks only")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        for name in sorted(ALL):
            print(f"{name}={str(name in selected).lower()}", file=output)
