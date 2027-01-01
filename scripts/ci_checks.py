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
            "crates/desktop/src/browser/installed_ladybird.rs",
            "scripts/windows-ladybird.py",
            "scripts/windows-ladybird.sha256",
            "scripts/tests/test_windows_ladybird.py",
        ),
        ("ladybird", "windows"),
    ),
    (("crates/host/tests/ladybird_browser.rs", "crates/host/tests/color_scheme.rs"), ("ladybird",)),
    (
        (
            "crates/host/tests/web.rs",
            "crates/host/tests/web/chromium_",
            "helpers/cef/src/",
            "helpers/cef/Cargo.",
            "helpers/cef/experimental/check-macos.sh",
            "helpers/cef/experimental/macos",
            "helpers/cef/experimental/build.py",
            "scripts/desktop-lab.sh",
            "scripts/macos-cef.py",
            "scripts/macho.py",
            "scripts/release_macos.py",
            "scripts/sign-macos.py",
            "scripts/windows-ubo.py",
        ),
        ("macos",),
    ),
    (("crates/host/tests/",), ()),
    (
        ("crates/surface/", "crates/host/", "helpers/gecko/prefs.js"),
        DESKTOP | {"ladybird"},
    ),
    # The lab embeds these guides. Other documentation changes need no build.
    (
        (
            "docs/APPLE.md",
            "docs/BROWSER.md",
            "docs/PERSONAL-SYNC.md",
            "scripts/install-relay-command.sh.in",
        ),
        ("core",),
    ),
    (("scripts/ci_checks.py", "scripts/tests/test_ci_checks.py"), ALL),
    (
        (
            "scripts/tests/prior_gecko.py",
            "helpers/gecko/build.py",
            "helpers/gecko/protection.js",
        ),
        DESKTOP,
    ),
    (("crates/relay/",), DESKTOP | {"core"}),
    (("crates/sync/tests/",), ("core",)),
    (
        (
            "crates/sync/",
            "crates/session/",
            "crates/wire/",
            "crates/zen/",
            "crates/version/",
            "crates/blocking/",
        ),
        ALL - {"ladybird"},
    ),
    (
        (
            "crates/desktop/src/page/webkit/policy.rs",
            "crates/desktop/src/page/webkit/mod.rs",
        ),
        DESKTOP,
    ),
    (
        (
            "helpers/ladybird/example.html",
            "helpers/ladybird/guide-check.html",
            "helpers/ladybird/guide-policy.txt",
        ),
        ("macos",),
    ),
    (
        (
            "docs/",
            "README.md",
            ".gitignore",
            "android/",
            "scripts/android-",
            "crates/android-update/",
            "vendor/gpui_renderer_wgpu/",
            "helpers/cef/",
            "helpers/gecko/",
            "helpers/ladybird/",
            "ios/Tests/",
            "scripts/tests/",
            "scripts/linux-",
            "scripts/browser-",
            "scripts/browser_stages.py",
            "scripts/cross-timing.py",
            "scripts/handoff_",
            "scripts/desktop-lab.",
            "scripts/prepare-personal.sh",
            "scripts/test-swift.sh",
            "scripts/macos-",
            "scripts/check-macos.py",
            "scripts/windows-",
            "scripts/sign-",
            "scripts/release_",
            "scripts/engine_updates.",
            ".github/workflows/engine-updates.yml",
            "artwork/Info.plist",
        ),
        (),
    ),
    (
        (
            "ios/",
            "scripts/ios-",
            "scripts/test-ios-simulator.sh",
            ".github/workflows/ios-simulator.yml",
            "crates/bindgen/",
        ),
        ("ios",),
    ),
    (
        (
            "vendor/gpui_platform_windows/",
            "vendor/gpui_renderer_d3d11/",
            "artwork/windows.rc",
            "artwork/mellow.ico",
        ),
        ("windows",),
    ),
    (
        (
            "crates/desktop/src/page/apple_cleanup.rs",
            "crates/desktop/src/browser/apple.rs",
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
            "crates/update/",
            "artwork/lucide/",
            "artwork/mellow.svg",
        ),
        DESKTOP,
    ),
    (("crates/lab/",), ("core",)),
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
