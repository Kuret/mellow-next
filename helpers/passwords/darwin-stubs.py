"""Generate link-only Darwin stubs from imports in the pinned Go toolchain."""

from pathlib import Path
import re
import sys


def main(goroot, output):
    sources = Path(goroot) / "src"
    frameworks = sources / "crypto/x509/internal/macos"
    for name, source in (
        ("CoreFoundation", frameworks / "corefoundation.go"),
        ("Security", frameworks / "security.go"),
        ("libresolv", sources / "internal/syscall/unix/net_darwin.go"),
    ):
        symbols = re.findall(
            r'^//go:cgo_import_dynamic \w+ (\w+) "([^"]+)"$',
            source.read_text(),
            re.MULTILINE,
        )
        symbols = [(symbol, path) for symbol, path in symbols if name in path]
        (install_name,) = {path for _, path in symbols}
        assert install_name.startswith(("/System/Library/Frameworks/", "/usr/lib/"))
        dest = Path(output)
        if name != "libresolv":
            dest /= f"{name}.framework"
            dest.mkdir()
        (dest / f"{name}.tbd").write_text(
            "--- !tapi-tbd\n"
            "tbd-version: 4\n"
            "targets: [ x86_64-macos, arm64-macos ]\n"
            f"install-name: '{install_name}'\n"
            "exports:\n"
            "  - targets: [ x86_64-macos, arm64-macos ]\n"
            f"    symbols: [ {', '.join('_' + symbol for symbol, _ in symbols)} ]\n"
            "...\n"
        )


if __name__ == "__main__":
    main(*sys.argv[1:])
