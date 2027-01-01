"""A tiny stand-in for the Chromium folder in a package."""

import hashlib
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import blocker_files


def windows(package):
    """The folder in a ZIP and the digests to pin for it."""
    names = package["chromium_files"]()
    files = {name: name.encode() for name in names}
    files["cef/mellowcef.dll"] = b"RunWinMain" + package["WEB"]
    digests = {
        name.removeprefix("cef/"): hashlib.sha256(body).hexdigest() for name, body in files.items()
    }
    language = "locales/en-US.pak"
    sdk = package["SDK"]
    pins = {name: digests[name] for name in package["CHROMIUM"] if name != sdk["LOCALES"]}
    pins[sdk["LOCALES"]] = sdk["locales_digest"]({language: digests[language]})
    return files, pins


def linux(package):
    """The desktop and the Chromium folder in a Linux package."""
    app = package["APP"]
    files = {name.removeprefix(app): b"x" for name in package["REQUIRED"]}
    for name, texts in package["PARTS"].items():
        files[name.removeprefix(app)] = b" ".join(texts)
    return files | blocker()


def blocker():
    """The real filter lists. Every package has the ones of this checkout."""
    return {name: path.read_bytes() for name, path in blocker_files.files().items()}
