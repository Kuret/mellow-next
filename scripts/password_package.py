"""Package the optional password helper only for local desktop tests."""

import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import tarfile
import tempfile
import zipfile
import zlib
from pathlib import Path

import engine_updates

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "helpers/passwords"
NOTICE = "credits/1password.txt"
LIMIT = 9_000_000


def enabled(*, trial=False):
    if os.environ.get("MELLOW_WITH_PASSWORDS") != "1":
        return False
    if trial or "MELLOW_TRIAL" in os.environ or any(k.startswith("MELLOW_RELEASE_") for k in os.environ):
        raise ValueError("mellow-passwords is for local testing only.")
    return True


def leaf(name):
    return name.replace("\\", "/").rsplit("/", 1)[-1].casefold().rstrip(". ")


def reject_distribution(names):
    for name in names:
        if leaf(name) in {"mellow-passwords", "mellow-passwords.exe"}:
            raise ValueError("mellow-passwords is for local testing only.")


def connector_versions():
    connector = (ROOT / "crates/passwords/src/connector.rs").read_text()
    return dict(re.findall(r'pub const (\w+): &str = "([^"]+)"', connector))


def desktop_markers():
    return (connector_versions()["PROTOCOL"].encode(), b"MellowRelease/v1/")


def verify(path, notice, desktop, system, arch):
    """Inspect embedded metadata without executing any packaged code."""
    pin = engine_updates.password_pins(ROOT)
    versions = connector_versions()
    protocol = versions["PROTOCOL"]
    if protocol.encode() not in desktop or b"MellowRelease/v1/" in desktop:
        raise ValueError("Choose a local desktop build with the current password protocol.")
    marker = f"mellow-passwords {versions['HELPER_VERSION']} {protocol} onepassword-sdk-go {pin['sdk']}"
    data = path.read_bytes()
    if versions["SDK_VERSION"] != pin["sdk"] or marker.encode() not in data:
        raise ValueError("Check the desktop password helper version.")

    info = json.loads(subprocess.check_output(
        ["go", "version", "-m", "-json", path], text=True,
        env={**os.environ, "GOTOOLCHAIN": "local", "GOWORK": "off", "GOTELEMETRY": "off"},
    ))
    settings = {s["Key"]: s["Value"] for s in info["Settings"]}
    required = {"GOOS": system, "GOARCH": arch, "CGO_ENABLED": "0" if system == "windows" else "1",
                "-tags": "desktop", "-trimpath": "true"}
    deps = info["Deps"]
    sdk = {"Path": engine_updates.PASSWORD_SDK, "Version": pin["sdk"], "Sum": pin["checksum"]}
    if (info["GoVersion"] != pin["go"] or info["Path"] != "mellow/passwords"
            or not required.items() <= settings.items() or any("Replace" in d for d in deps)
            or [d for d in deps if d["Path"] == sdk["Path"]] != [sdk]):
        raise ValueError("Check the password helper build settings and dependencies.")
    headers = {f"Go {pin['go']}", *(f"{d['Path']} {d['Version']}" for d in deps)}
    if notice != (SOURCE / "NOTICES.txt").read_bytes() or not headers <= set(notice.decode().splitlines()):
        raise ValueError("Check the password helper notices.")
    # Same deflate level as the ZIP and opt-in tarball. Excludes container headers.
    size = sum(len(zlib.compress(body, 4)) for body in (data, notice))
    if size > LIMIT:
        raise ValueError(f"Password helper exceeds the compressed size budget ({size} bytes).")
    print(f"{system}/{arch} {marker} · SHA256 {hashlib.sha256(data).hexdigest()} · {size} compressed bytes")


def stage(root, system, arch, *, desktop=None):
    """Build directly into a fresh staging directory, never reuse a sibling binary."""
    if not enabled():
        return {}
    root = root.resolve()
    mac = system == "darwin"
    folder = root / "MacOS" if mac else root
    credits = root / ("Resources/Credits" if mac else "credits")
    suffix = ".exe" if system == "windows" else ""
    path = folder / ("mellow-passwords" + suffix)
    if desktop is None:
        desktop = (folder / ("mellow-desktop" + suffix)).read_bytes()
    engine_updates.password_pins(ROOT)
    subprocess.run([SOURCE / "build.sh", system, arch, path], check=True,
                   env={**os.environ, "GOPROXY": "off"})
    if path.is_symlink() or not path.is_file() or (system != "windows" and not path.stat().st_mode & stat.S_IXUSR):
        raise ValueError("Expected an executable password helper.")
    credits.mkdir(parents=True, exist_ok=True)
    notice = credits / "1password.txt"
    shutil.copyfile(SOURCE / "NOTICES.txt", notice)
    verify(path, notice.read_bytes(), desktop, system, arch)
    return {p.relative_to(root).as_posix(): p for p in (path, notice)}


CONNECTORS = {
    "windows": "Mellow-Next-1Password-Windows-x64.zip",
    "linux": "Mellow-Next-1Password-Linux-x64.tar.gz",
}


def personal_connector(folder, system, desktop):
    """Offer the local helper separately on the owner-only download page."""
    if not enabled():
        return
    archive = folder / CONNECTORS[system]
    with tempfile.TemporaryDirectory() as work:
        files = stage(Path(work), system, "amd64", desktop=desktop)
        if system == "windows":
            with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED, compresslevel=4) as output:
                for name, path in files.items():
                    output.write(path, name)
        else:
            with tarfile.open(archive, "x:gz", compresslevel=4) as output:
                for name, path in files.items():
                    output.add(path, arcname=name)


class Archive:
    """Collect just the optional helper and notices during the existing archive pass."""

    def __init__(self, system):
        self.system = system
        self.name = "mellow-passwords.exe" if system == "windows" else "mellow-passwords"
        self.files = {}

    def relevant(self, name):
        return leaf(name) in {"mellow-passwords", "mellow-passwords.exe", "1password.txt"}

    def read(self, name, stream):
        if name not in {self.name, NOTICE} or name in self.files:
            raise ValueError("Unexpected password helper entry.")
        limit = (48 if name == self.name else 1) << 20
        data = stream.read(limit + 1)
        if not 0 < len(data) <= limit:
            raise ValueError("Invalid password helper entry size.")
        self.files[name] = data

    def check(self, desktop):
        if not self.files and not enabled():
            return
        if set(self.files) != {self.name, NOTICE}:
            raise ValueError("Missing password helper or notices.")
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / self.name
            path.write_bytes(self.files[self.name])
            verify(path, self.files[NOTICE], desktop, self.system, "amd64")


def check_zip(archive, desktop):
    passwords = Archive("windows")
    for item in archive.infolist():
        if passwords.relevant(item.filename):
            if item.orig_filename != item.filename or stat.S_IFMT(item.external_attr >> 16) not in (0, stat.S_IFREG):
                raise ValueError("Expected a regular password helper file.")
            with archive.open(item) as stream:
                passwords.read(item.filename, stream)
    passwords.check(desktop)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("system", choices=("linux", "darwin"))
    cli.add_argument("arch", choices=("amd64", "arm64"))
    cli.add_argument("directory", type=Path)
    args = cli.parse_args()
    stage(args.directory, args.system, args.arch)
