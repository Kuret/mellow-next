"""Choose GitHub checks for the entire push to master."""

import os
import subprocess
from pathlib import Path

ALL = frozenset(("core", "windows", "macos", "ios", "ladybird"))
DESKTOP = frozenset(("windows", "macos"))
# These must remain in sync with the inputs of each build. New crates and
# unclassified paths run every check until we know their dependants.
SCOPE = (
    (
        (
            "crates/ladybird-browser/",
            "scripts/windows-ladybird.py",
            "scripts/tests/test_windows_ladybird.py",
        ),
        ("ladybird",),
    ),
    (("crates/surface/", "crates/host/"), DESKTOP | {"ladybird"}),
    (
        (
            "docs/",
            "README.md",
            ".gitignore",
            "android/",
            "scripts/android-",
            "crates/android-update/",
        ),
        (),
    ),
    (
        (
            "ios/",
            "scripts/ios-",
            "scripts/test-ios-simulator.sh",
            ".github/workflows/ios-simulator.yml",
            "scripts/test-swift.sh",
            "crates/bindgen/",
        ),
        ("ios",),
    ),
    (
        (
            "scripts/windows-",
            "scripts/desktop-lab.ps1",
            "vendor/gpui_platform_windows/",
            "vendor/gpui_renderer_d3d11/",
            "artwork/windows.rc",
            "artwork/mellow.ico",
        ),
        ("windows",),
    ),
    (
        (
            "scripts/macos-",
            "scripts/check-macos.py",
            "scripts/sign-macos.py",
            "artwork/Info.plist",
            "crates/desktop/src/page/apple/",
            "crates/desktop/src/page/webkit/",
            "crates/desktop/src/page/comparison/macos/",
        ),
        ("macos",),
    ),
    (
        (
            "crates/desktop/",
            "crates/downloads/",
            "helpers/cef/",
            "helpers/gecko/",
            "helpers/ladybird/",
            "scripts/desktop-lab.sh",
        ),
        DESKTOP,
    ),
    (("crates/relay/", "crates/lab/"), ("core",)),
    (("crates/wayland/", "helpers/webkit/", "vendor/gpui_platform_linux/"), ()),
)


def checks(paths):
    selected = set()
    for path in paths:
        for prefixes, names in SCOPE:
            if path.startswith(prefixes):
                selected.update(names)
                break
        else:
            return ALL
    return selected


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
